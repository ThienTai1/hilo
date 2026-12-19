# Agent Loop Architecture

Hilo's agent loop cleanly separates **core logic** from **presentation**. The `Agent` type owns the provider, tools, permissions, and context—but delegates all UI updates through the [`AgentUi`](./src/agent/ui.rs) trait.

---

## Core Components

### 1. `src/agent/core.rs` — Agent Core

```rust
pub struct Agent {
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    permissions: PermissionLayer,
    context: ContextBuilder,
    runtime: RuntimeConfig,
    tool_context: ToolContext,
}
```

#### Key Methods

| Method | Purpose |
|--------|---------|
| `run_turn()` | Simple turn execution |
| `run_turn_with_cancel()` | Cooperative cancellation support |
| `stream_response()` | Streams model output chunk-by-chunk |
| `execute_call()` | Resolves, approves, executes a tool call |
| `persist_cancelled_calls()` | Keeps history consistent when cancelled |

#### Turn Lifecycle

```rust
pub async fn run_turn_with_cancel(
    &self,
    store: &SessionStore,
    session: &mut Session,
    input: &str,
    project_instructions: Option<&str>,
    ui: &mut U,
    cancellation: &Cancellation,
) -> Result<TurnOutcome>
```

1. **Append user input** to session history
2. **Loop** (max `max_tool_iterations` times):
   - Check for cancellation or timeout
   - Build context messages from session
   - Stream model response with UI callbacks
   - If no tool calls → return `TurnOutcome`
   - If tool calls exist:
     - For each call:
       - Update UI (pending, start, result)
       - Permission decision (auto/ask/deny)
       - Execute tool or run Code Mode script
       - Append tool result to session
3. **Return** accumulated `TurnOutcome`

#### Tool Execution Flow

```rust
async fn execute_call(
    &self,
    call: &ToolCall,
    ui: &mut U,
    cancellation: &Cancellation,
) -> Result<ToolOutcome>
```

1. Check if `is_program` (Code Mode tool)
2. If tool not found and not Code Mode → return error
3. Determine risk level from tool definition
4. Call UI with `on_tool_pending()`
5. Permission decision:
   - `Deny` → deny error
   - `Ask` → request approval via UI (with timeout)
     - Timeout → auto-reject
   - `Allow` or `AlwaysAllow` → proceed
6. Execute tool with 5s buffer over configured timeout:
   - Tool runs on executor thread
   - Code Mode spawns blocking interpreter task
7. Call UI with `on_tool_result()`
8. Return outcome

#### Stream Response Flow

```rust
async fn stream_response(
    &self,
    request: ChatRequest,
    ui: &mut U,
    cancellation: &Cancellation,
) -> Result<StreamedResponse>
```

```rust
loop {
    tokio::select! {
        changed = cancel_rx.changed() => {
            if *cancel_rx.borrow() { return Err(Cancelled); }
            continue;
        }
        next = stream.next() => next,
    }
}
```

Handles `StreamEvent` variants:
- `Reasoning(delta)` → UI receives chunk
- `Text(delta)` → UI receives chunk  
- `ToolCall(call)` → push to vector
- `Usage(token_usage)` → update totals
- `Done` → exit loop

---

### 2. `src/agent/ui.rs` — Presentation Contract

```rust
#[async_trait]
pub trait AgentUi {
    fn on_reasoning(&mut self, text: &str);
    fn on_text(&mut self, text: &str);
    fn on_usage(&mut self, usage: &TokenUsage);
    fn on_tool_pending(&mut self, call: &ToolCall);
    fn on_tool_start(&mut self, call: &ToolCall);
    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome);
    fn on_tool_cancelled(&mut self, call: &ToolCall);
    fn on_approval_closed(&mut self, request_id: &str);
    async fn approve(&mut self, request: &ApprovalRequest) -> ApprovalDecision;
}
```

#### Implementations

| Type | Use Case |
|------|----------|
| `ChannelUi` (channel.rs) | TUI client via mpsc events |
| `NonInteractiveUi` (ui.rs) | CLI/pipe streams, denies approvals |
| Tests | Mock implementations for unit tests |

#### Non-Interactive UI (for non-TUI runs)

```rust
pub struct NonInteractiveUi {
    pub denied: usize,
}
```

- Prints to stdout/stderr
- Auto-denies all approvals
- Used in CLI mode and tests

---

### 3. `src/agent/cancel.rs` — Cancellation Support

```rust
pub struct Cancellation {
    tx: watch::Sender<bool>,
}
```

#### Pattern

```rust
tokio::select! {
    _ = cancellation.cancelled() => { return Err(Cancelled); }
    result = slow_async_call() => result,
}
```

- Cloneable (for sharing between tasks)
- Broadcast channel (all receivers see signal immediately)
- Never panics—cooperative cancellation at async boundaries
- Returns `HiloError::Cancelled` instead of aborting

#### Use Cases

- TUI user presses Ctrl+C
- User interrupts long-running tool call
- Switching models mid-turn (graceful shutdown)

---

## Tool Mode Strategies

### Direct Mode

Tools are provided directly to the model:
- Tool calls appear in assistant response
- Each call resolved sequentially

### Code Mode

```rust
let is_program = self.runtime.tool_mode == ToolMode::Code 
    && call.name == program::TOOL_NAME;
```

- Single `execute` tool receives `{"code": "..."}`
- Interpreter spawns blocking thread
- Host calls (`HostReply`) approved by permission layer
- Nested calls also go through `execute_call()`

---

## Session Store Integration

The agent appends entries to the append-only session store:

```rust
EntryKind::User { content }
EntryKind::Reasoning { content }
EntryKind::Assistant { content, tool_calls }
EntryKind::ToolResult { tool_call_id, tool_name, content, is_error }
```

This creates a valid conversation log—even for cancelled turns.

---

## TurnOutcome Structure

```rust
pub struct TurnOutcome {
    pub text: String,              // Final answer
    pub tool_calls: usize,         // Total tools invoked
    pub usage: TokenUsage,         // Last request
    pub total_usage: TokenUsage,   // Sum across all requests
    pub context_tokens: Option<u64>,
    pub elapsed: Duration,
}
```

---

## Future Work (TODO)

- [ ] Export/import transcript/session snapshots
- [ ] Persistent transcript history (JSONL file)
- [ ] Multi-window/instance support
- [ ] Theme customization (colors, fonts)
- [ ] Keyboard shortcuts documentation
- [ ] Accessibility improvements (screen readers, high contrast)
- [ ] Integration tests for TUI event loops
- [ ] Benchmark tool execution timeouts and approval latency
- [ ] Add structured logging to agent loop events

---

## Test Coverage

```rust
// src/tui/state.rs tests
- model_command_opens_picker_with_active_endpoint_selected()
- picker_navigation_selects_endpoint_without_submitting_to_model()
- usage_events_track_context_and_turn_totals()
- finish_uses_outcome_totals_for_status_and_runtime()
- context_window_follows_the_active_endpoint()
// src/tui/channel.rs tests
- compact_truncates_on_char_boundaries()
- preview_keeps_two_lines()
// src/agent/cancel.rs tests
- observes_cancellation()
```

---

## File Paths

| File | Purpose |
|------|---------|
| `src/tui/mod.rs` | TUI entry point + event loop |
| `src/tui/state.rs` | State model + key handling |
| `src/tui/command.rs` | Action/Command types |
| `src/tui/channel.rs` | Agent ↔ TUI bridge |
| `src/tui/render.rs` | Ratatui frame renderer |
| `src/agent/core.rs` | Agent core + turn loop |
| `src/agent/ui.rs` | Presentation trait + NonInteractiveUi |
| `src/agent/cancel.rs` | Cancellation pattern |
| `src/permission/mod.rs` | Approval policy layer |

---

## Key Statistics

- **State fields**: ~28 public fields in `TuiState`
- **Transcript entries**: Unbounded (only viewport scrolled)
- **Frame rate**: ~8.3 FPS (120ms tick, but redraw on events too)
- **Event channel**: mpsc unbounded (from TUI to agent task)
- **Max tool timeout**: 60s configurable
- **Cancellation**: `tokio::sync::watch` broadcast channel
- **Iteration limit**: Configurable via `max_tool_iterations`
- **Timeout fallback**: Tool execution + 5s buffer

---

*Part of Hilo Architecture documentation.*
