# ADR 0012: GPUI desktop client with feature crates under `crates/gui`

## Status

Accepted.

## Context

Hilo needs a native desktop client that works on macOS, Linux, and Windows
without adding an agent framework or duplicating agent, provider, session, or
permission logic. The earlier single GPUI crate mixed the window shell, one
large workspace view, search, settings, and shared widgets in flat modules,
which made tabs and feature ownership hard to evolve independently.

## Decision

- The desktop client is built on GPUI (through `gpui` / `gpui_platform`),
  with all GUI code under `crates/gui/` grouped into five workspace crates:
  - `hilo-app` (`crates/gui/app`) — window, tab strip and `TabSet` model,
    global tab shortcuts, request routing;
  - `hilo-workspace` (`crates/gui/workspace`) — one tab's transcript,
    composer, panel state, approvals/questions, slash commands, and session
    interactions;
  - `hilo-search` (`crates/gui/search`) — transcript find model/view,
    filters, and slash/`@file` suggestion matching;
  - `hilo-settings` (`crates/gui/settings`) — editable settings, models,
    permissions, desktop observation, and provider account dialog model;
  - `hilo-shared` (`crates/gui/shared`) — theme tokens, markdown/composer
    primitives, widgets, recent items, and the external-editor launcher.
- Dependency direction is `shared` ← `search` ← `workspace`, `settings` →
  `shared`, and `app` → all feature crates. Only `workspace → search` is an
  allowed feature-to-feature dependency; `workspace` also consumes `settings`
  through its public action/host boundary. No feature reaches into another's
  internals.
- The GUI remains presentation-only. Agent turns, permissions, sessions, and
  tools stay in `hilo-core`; every tool call goes through the core permission
  layer, and all tests use mock providers.
- Multi-session support starts with tabs in a single window: one
  `WorkspaceView` entity per tab, so transcript scroll, composer draft, panel
  or modal, and steering queues are isolated per tab. Tabs are created by the
  app shell in response to workspace `WorkspaceRequest`s.
- Bare `hilo` launches the GUI when a display is available; `--tui` forces
  Ratatui, `--gui` remains an explicit alias, and headless/SSH/`HILO_NO_GUI=1`
  environments fall back to the terminal interface.
- Reasoning visibility moves from `Cmd/Ctrl+T` to `Cmd/Ctrl+R` so
  `Cmd/Ctrl+T` can open a new tab. Panel shortcuts move to
  `Cmd/Ctrl+Shift+1…9`.
- Files open only in an external editor (`$HILO_EDITOR` → `$VISUAL` →
  `$EDITOR` → platform opener). There is no in-app file viewer/editor.

## Alternatives

- Keep one flat `hilo-gui` crate: simpler initially, but the view/state
  monolith made tabs, search, and settings hard to test or change safely.
- Embed an in-app editor: rejected to keep scope and permission surfaces small
  and reuse the user's editor.
- Multiple OS windows for sessions: tabs-first was chosen for a simpler window
  and shortcut model; multiple windows can layer on the same per-tab entities.

## Consequences

- Existing CLI launch code depends on `hilo-app` instead of `hilo-gui`; old
  flat modules were removed after migration.
- New feature work extends the relevant crate boundary and, when presentation
  needs new agent data, extends `AgentUi`/core contracts first.
- Concurrent tabs share one `Arc<CoreApp>`; session files and config access
  rely on the core's locking and per-session files. Global mutations such as
  settings saves remain serialized behind the core locks, while each tab owns
  its own mutable `Session` and turn cancellation handle.
