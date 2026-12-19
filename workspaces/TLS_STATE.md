# TUI State Summary

Hilo's TUI is a full-screen terminal UI built with **Ratatui**, running as a separate client alongside the agent loop. It communicates via an event channel (`UiEvent`) and manages all presentation state in [`TuiState`](./src/tui/state.rs).

---

## Core Components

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

Each frame:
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

## File Paths

| File | Purpose |
|------|---------|
| `src/tui/mod.rs` | TUI entry point + event loop |
| `src/tui/state.rs` | State model + key handling |
| `src/tui/command.rs` | Action/Command types |
| `src/tui/channel.rs` | Agent ↔ TUI bridge |
| `src/tui/render.rs` | Ratatui frame renderer |
| `src/tui/markdown.rs` | Markdown rendering (if used) |

---

## Key Statistics

- **State fields**: ~28 public fields in `TuiState`
- **Transcript entries**: Unbounded (only viewport scrolled)
- **Frame rate**: ~8.3 FPS (120ms tick, but redraw on events too)
- **Event channel**: mpsc unbounded (from TUI to agent task)
- **Max tool timeout**: 60s configurable

---

*Part of Hilo Architecture documentation.*
