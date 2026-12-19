# ADR 0006: Ratatui TUI as a channel-driven client

## Status
Accepted

## Context
The PRD keeps the CLI as the first interface and allows a richer TUI later. The
agent core already depends only on the `AgentUi` trait, so a second interface
should not require changes to the loop. The TUI must stream text, show tool
activity, and prompt for approvals while the agent is running.

## Decision
Add a full-screen Ratatui/crossterm client behind `--tui`.

- The TUI owns rendering and input in an event loop, with typed `TuiCommand`
  actions and `UiEvent` agent events.
- A Tokio task runs `App::run_turn_with_cancel` for the submitted prompt.
- A `ChannelUi` implements `AgentUi` and sends `UiEvent`s over an unbounded
  channel: text deltas, tool lifecycle events, approval requests, and the
  finished turn (updated session + result).
- Approval requests carry a `oneshot::Sender<ApprovalDecision>`; the TUI modal
  answers with `Allow`, `AlwaysAllow`, or `Reject`. Agent Core enforces policy and
  owns the session grant.
- Cancellation is cooperative via a shared `watch` signal, not task abortion.
  The agent returns `HiloError::Cancelled` and persists cancelled tool results.
- The TUI replays persisted session entries when resuming.
- Slash commands (`/help`, `/model`, `/settings`, `/clear`, `/reasoning`,
  `/quit`) are presentation commands. `/model` updates session metadata to
  another configured endpoint; `/settings` edits runtime and permission values
  and asks `App` to validate and write the TOML config atomically. Model and
  provider selection stay in Agent Core, and settings never write provider
  credentials.
- Terminal state, including keyboard-enhancement flags, is restored through a
  `Drop` guard.
- The agent task is cancelled and aborted if the user quits mid-turn.

## Alternatives
- Render directly inside `AgentUi`: rejected; couples presentation to the core
  and makes the loop terminal-dependent.
- Await the turn on the TUI thread: rejected; blocks input and redraws.
- A separate TUI process speaking a protocol: deferred; unnecessary for personal
  single-process use.
- Abort the task for interruption: rejected; it bypasses session consistency and
  can leave a tool call without a result.

## Consequences
- CLI and TUI are interchangeable clients of the same runtime.
- Agent, provider, and tool behaviour is unchanged by the TUI.
- TUI state transitions are unit-testable without a terminal.
- Quitting mid-turn still aborts after cancellation, but normal interruption
  returns a consistent session snapshot.
