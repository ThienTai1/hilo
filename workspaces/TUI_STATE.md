---

## Key Statistics

- **State fields**: ~28 public fields in `TuiState`
- **Transcript entries**: Unbounded (only viewport scrolled)
- **Frame rate**: ~8.3 FPS (120ms tick, but redraw on events too)
- **Event channel**: mpsc unbounded (from TUI to agent task)
- **Max tool timeout**: 60s configurable

---

## Key Statistics

### 1. `src/tui/mod.rs` — Main Entry Point

```rust
pub async fn run(app: App, session: Session) -> Result<()> {
    // Terminal ownership + event loop
}
```

- **TerminalSession**: Owns the terminal, handles keyboard/mouse enhancements, guarantees restoration on drop
- **run_loop()**: Spawns an agent task per turn, polls events (tick, UI, keyboard), renders each frame (120ms tick)
- **Key handling**: Maps keys to [`Action`] → [`TuiCommand`]

### 2. `src/tui/state.rs` — State Management

```rust
pub struct TuiState {
    pub entries: Vec<TranscriptEntry>,       // Transcript log
    pub streaming: String,                    // Current model stream
    pub reasoning: String,                    // Reasoning buffer
    pub input: String,                        // User input
    pub cursor: usize,
    pub running: bool,                        // Agent task active?
    pub pending: Option<PendingApproval>,     // Pending approval modal
    pub scroll_from_bottom: usize,            // Transcript viewport offset
    pub tick: usize,                          // Frame counter
    pub status: String,                       // Status line
    pub project: String,                      // Git repo path
    pub endpoint: String,
    pub model: String,
    pub session_id: String,
    pub settings: SettingsState,              // Editable config state
    pub endpoints: Vec<EndpointSummary>,      // Available endpoints
    pub palette_selected: usize,              // Autocomplete cursor
    pub show_reasoning: bool,
    pub model_picker_open: bool,
    pub project_branch: Option<String>,
    pub context_files: Vec<String>,
    pub models: Vec<String>,
    pub turn_usage: TokenUsage,
    pub turn_started: Option<Instant>,
    pub turn_elapsed: Option<Duration>,
    ...
}
```

### 3. `src/tui/command.rs` — Action Types

```rust
pub enum TuiCommand {
    Submit(String),
    Interrupt,
    Approve { request_id, decision },
    SwitchModel(String),
    SaveSettings(EditableSettings),
    LoadModels(String),
    SelectModel(String),
    Login(Option<String>),
    Logout(Option<String>),
    Refresh,
    Quit,
}

pub enum SlashCommand {
    Help, Model(Option<String>), Settings, Clear, Quit, Reasoning,
    Login(Option<String>), Logout(Option<String>), Unknown(String)
}
```

### 4. `src/tui/channel.rs` — Agent ↔ TUI Bridge

- **UiEvent**: Events from agent loop (reasoning, tool calls, approvals, auth)
- **ChannelUi**: Implements `AgentUi`, sends UI updates via mpsc channel
- **ChannelAuthInteraction**: Implements `AuthInteraction`, handles sign-in flow

---

## Transcript Model

```rust
pub struct TranscriptEntry {
    pub speaker: Speaker,      // User/Assistant/Reasoning/Tool/System/Error
    pub text: String,
    pub tool_running: bool,    // Is a tool still running?
    pub tool_error: bool,
    pub expanded: bool,        // Expand/collapse long tool output
    pub ui_detail: Option<String>,  // Optional truncation preview
    pub tool_call_id: Option<String>,
}
```

---

## Key Handling Flow

1. User types → `handle_key()` in TuiState
2. Returns [`Action`] (e.g., `Submit("hello")`)
3. Converted to [`TuiCommand`] via `into_command()`
4. Command dispatched to run_loop task
5. Agent executes, sends back `UiEvent`s
6. State updates (`apply_event()`)
7. Next render frame draws updated state

---

## Slash Commands

| Command        | Description                      |
|----------------|----------------------------------|
| `/help`        | Show commands                   |
| `/model [name]`| Switch endpoint/model           |
| `/login provider` | Sign in to auth provider       |
| `/logout [provider]` | Remove stored credential     |
| `/settings`    | Open settings modal             |
| `/clear`       | Clear transcript                |
| `/reasoning`   | Toggle reasoning display        |
| `/quit`        | Exit Hilo                       |

---

## Event Flow Diagram

```
[Keyboard] → handle_key() → Action → TuiCommand → [run_loop task]
                                              ↓
                                    [tokio::spawn agent task]
                                              ↓
                                      [App.run_turn_with_cancel()]
                                              ↓
                                   UiEvent (reasoning, tool, usage)
                                              ↓
                                           apply_event()
                                              ↓
                                    State updated + render.draw()
```

---

## Rendering (`src/tui/render.rs`)

Not included here, but each frame:

1. Clear terminal buffer
2. Draw header (status, project, branch)
3. Render transcript (scroll offset applied)
4. Draw input line + cursor
5. Show palette suggestions if applicable
6. Open modals (approval, auth, settings, model picker)

---

## State Transitions

### Turn Lifecycle

```
ready → working… (Submit) 
       ↓ [agent task running]
     (reasoning/streaming/approvals in parallel)
       ↓
    done | interrupted | error → ready
```

### Approval Flow

```
[Approval needed from agent] → PendingApproval(state) 
                              ↓ User presses Y/A/N/Esc
                        Respond with Allow/Reject/AlwaysAllow
                        ↓ Agent receives decision
                      Continue turn or abort
```

---

## Settings (via `/settings`)

| Setting                | Default    | Description                          |
|------------------------|------------|--------------------------------------|
| `thinking`             | off        | Show reasoning stream in TUI         |
| `max turn seconds`     | 300        | Max time to wait for agent turn      |
| `tool timeout seconds` | 60         | Timeout per tool execution           |
| `approval timeout`     | 300        | How long to wait for user approval   |
| `auto approve shell`   | off        | Auto-approve shell tools             |
| `auto approve destructive` | off    | Auto-approve destructive tools       |

---

## Future Work (TODO)

- [ ] Export/import transcript/session snapshots
- [ ] Persistent transcript history (JSONL file)
- [ ] Multi-window/instance support
- [ ] Theme customization (colors, fonts)
- [ ] Keyboard shortcuts documentation
- [ ] Accessibility improvements (screen readers, high contrast)
- [ ] Integration tests for TUI event loops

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
```

---

## File Paths Summary

| File | Purpose                          |
|------|----------------------------------|
| `src/tui/mod.rs`     | TUI entry point + event loop    |
| `src/tui/state.rs`   | State model + key handling      |
| `src/tui/command.rs` | Action/Command types            |
| `src/tui/channel.rs` | Agent ↔ TUI bridge              |
| `src/tui/render.rs`  | Ratatui frame renderer          |
| `src/tui/markdown.rs`| Markdown rendering (if used)   |

---

## Key Statistics

- **State fields**: ~28 public fields in `TuiState`
- **Transcript entries**: Unbounded (only viewport scrolled)
- **Frame rate**: ~8.3 FPS (120ms tick, but redraw on events too)
- **Event channel**: mpsc unbounded (from TUI to agent task)
- **Max tool timeout**: 60s configurable

---

*Generated automatically from codebase analysis. Last updated: now.*

---

# Agent Loop Summary

## Architecture Overview

Hilo's agent loop is a clean separation between **core logic** and **presentation**. The `Agent` type in `src/agent/core.rs` owns the provider, tools, permissions, and context—but delegates all UI updates through the `AgentUi` trait.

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
   - If iteration limit reached → `IterationLimit` error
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

```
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

## File Paths Summary

| File | Purpose |
|------|---------|
| `src/tui/mod.rs` | TUI entry point + event loop |
| `src/tui/state.rs` | State model + key handling |
| `src/tui/command.rs` | Action/Command types |
| `src/tui/channel.rs` | Agent ↔ TUI bridge |
| `src/tui/render.rs` | Ratatui frame renderer |
| `src/tui/markdown.rs` | Markdown rendering (if used) |
| `src/agent/core.rs` | Agent core + turn loop |
| `src/agent/ui.rs` | Presentation trait + NonInteractiveUi |
| `src/agent/cancel.rs` | Cancellation pattern |
| `src/permission/mod.rs` | Approval policy layer |
| `src/provider/mod.rs` | Provider abstraction |
| `src/tools/mod.rs` | Tool registry |
| `src/session/mod.rs` | Session model + JSONL store |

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
