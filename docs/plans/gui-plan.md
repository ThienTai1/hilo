# Hilo GUI Plan — Tasks by Crate

Scope: GPUI desktop client, first-class on **macOS, Linux, and Windows**.
Owners: **[Agent]** = I implement in the repo · **[You]** = decisions,
credentials, manual QA, or sign-off only you can do · **[Both]** = I
implement, you verify.

## Locked decisions

- GUI framework: **GPUI**.
- Platforms: **macOS, Linux, Windows** (all three packaged and tested).
- Multi-session model: **tabs first** (single window, one session per tab).
- File viewing/editing: **open in external editor only** — no in-app file
  viewer/editor.
- Default interactive mode: **GUI is the default** for bare `hilo`.
- Target crate layout (reference tree):

```
crates/
└── gui/
    ├── app/
    │   └── src/main.rs    # Compose windows and features (tabs, shell, routing)
    ├── workspace/
    │   └── src/           # lib.rs, model.rs, commands.rs, workspace_view.rs, rename_dialog.rs
    ├── search/
    │   └── src/           # lib.rs, model.rs, commands.rs, search_view.rs, filters.rs
    ├── settings/
    │   └── src/           # lib.rs, model.rs, settings_view.rs, account_dialog.rs
    └── shared/
        └── src/           # lib.rs, recent_items.rs, shared UI/capability primitives
```

Still pending your approval before attachment work: extending the core
attachment contract for image/screenshot paste and drag-drop. Not needed for
tabs.

## Target crate layout and ownership

Package names: `hilo-app`, `hilo-workspace`, `hilo-search`, `hilo-settings`,
`hilo-shared`, all located under `crates/gui/`. The existing
`crates/gui/src` contents move into these sub-crates; `crates/gui` itself
keeps only the grouped sub-crate folders. `hilo --gui` and the new default
route call `hilo-app`.

| Crate | Responsibility | Existing `crates/gui` code it absorbs |
|---|---|---|
| `app` (`src/main.rs`, plus lib entry for CLI) | App startup, window, tab strip and tab model, native menu, global shortcuts, theme/font application, event routing between tabs and features, update/diagnostics, cross-feature command dispatch | `lib.rs`, window launch from `view.rs`, `commands.rs` shell parts, `desktop.rs` entry points |
| `workspace` (`lib.rs`, `model.rs`, `commands.rs`, `workspace_view.rs`, `rename_dialog.rs`) | Per-session state and UI: transcript, tool cards, composer, steering/follow-ups, approval/question modals, sidebar session list for the active workspace, session rename/fork/delete dialogs, per-session slash commands, `GuiChannelUi` bridge | `channel.rs`, `state.rs` session/transcript parts, `composer.rs`, `transcript.rs`, `markdown.rs` rendering, `suggestions.rs` consumption, most of `view.rs` |
| `search` (`lib.rs`, `model.rs`, `commands.rs`, `search_view.rs`, `filters.rs`) | Transcript find, saved-session search, `@file` and `/command` filtering; shared query/filter model reusable by workspace and app palette | `state.rs` find/search fields, `commands.rs` search bits, `suggestions.rs`, Find panel in `view.rs` |
| `settings` (`lib.rs`, `model.rs`, `settings_view.rs`, `account_dialog.rs`) | Settings panel, editable draft and save, models/endpoints panel, permissions panel, provider account/login/logout dialog, desktop permission requests | Settings/Models/Permissions/Desktop panels in `view.rs`, `state.rs` settings/permission/model fields, `desktop.rs` |
| `shared` (`lib.rs`, `recent_items.rs`, plus primitives) | Stable capabilities with multiple owners: theme tokens, fonts/zoom, focus/button/modal/input primitives, clipboard, external-editor opener, OS notifications, platform helper (shortcut modifier, file paths), recent projects/sessions/prompt history | Theme constants, `nav_button`/shared UI helpers from `view.rs`, text input handling helpers |

Dependency rules:
- `shared` depends on neither other feature crate; it may depend on
  `hilo-core` types only where needed (never feature state).
- `search` → `shared`.
- `workspace` → `shared`, `search`.
- `settings` → `shared`.
- `app` → `workspace`, `search`, `settings`, `shared`.
- Cross-feature actions (e.g. workspace opens Models picker, app palette jumps
  to a setting) go through feature commands/events defined in each crate's
  `lib.rs`; `app` routes them. No feature reaches into another's internals.
- None of these crates add GUI dependencies or branches to `hilo-core`.

## Remaining decisions to confirm (small)

| Task | Owner |
|---|---|
| Confirm package/crate names above (`hilo-app` etc.) or provide preferred names | You |
| Confirm fate of the line-based client: keep behind `--cli`/`--line`, or retire it | You |
| Approve core attachment contract change for image paste/drag-drop | You (when we reach it) |
| Confirm rebinding reasoning toggle off `Cmd/Ctrl+T` so it can be "new tab" | You |

## Wave 1 — Restructure into target crates (before feature work)

| Task | Owner |
|---|---|
| Review and land the existing uncommitted GPUI/core/TUI changes (split commits as you prefer) | You |
| Add ADR `docs/adr/0012-gpui-desktop-client.md` (GPUI, cross-platform, crate boundaries) | Agent |
| Create sub-crates `crates/gui/app`, `crates/gui/workspace`, `crates/gui/search`, `crates/gui/settings`, `crates/gui/shared`; move existing `crates/gui/src` code into them and remove the old flat crate; update root workspace members and root `hilo-gui` dependency → `hilo-app` | Agent |
| Split `view.rs`/`state.rs` into the feature crates per the ownership table; give each crate a `lib.rs` boundary (model, commands, view) | Agent |
| Add platform build/existence smoke check for GPUI on macOS + Linux + Windows CI before deeper work | Agent |
| Ensure `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass after the move | Agent |
| Verify the app still runs identically after restructure (manual smoke) | Both |

## Wave 2 — Tabs first

### Tab model and shell (`crates/gui/app`)

| Task | Owner |
|---|---|
| Define `TabId`, `Tab` (session, workspace handle, title, running/attention indicator), `TabSet` state and pure reducer | Agent |
| Add tab commands: new tab, activate tab, close tab, close others/left/right optionally, cycle next/prev tab | Agent |
| Add tab strip UI in `app` shell above the workspace: click activate, close button, new-tab button, running spinner/dot, long-title truncation, overflow scrolling | Agent |
| Tag per-tab events: `GuiChannelUi`/background task events carry `TabId`; route to the owning tab only | Agent |
| Route global events (models loaded, sessions refreshed, settings saved, update progress) to the requesting tab or app-level state as appropriate | Agent |
| Closing a running tab prompts cancel/keep-open; closing idle tab removes workspace instance | Agent |
| Switching tabs preserves each tab's transcript scroll, composer draft, open panel/modal state, pending steering/follow-up queue | Agent |
| Keyboard: `Cmd/Ctrl+T` new tab, `Cmd/Ctrl+W` close tab, `Cmd/Ctrl+Tab` / `Ctrl+Shift+Tab` cycle, `Cmd/Ctrl+1…9` switch tab | Agent |
| Rebind reasoning toggle currently on `Cmd/Ctrl+T`; update README, GUI help panel, TUI key references if changed | Agent |
| Per-tab slash `/new` and session switching update/create tabs rather than replacing the whole window state | Agent |
| Tests for `TabSet` reducer, close-running behaviour, tab event routing, per-tab state isolation | Agent |
| Manual QA: two tabs with concurrent running turns, independent streaming, approvals in non-active tab attract attention, close/switch during run | Both |

### Cross-feature coordination for tabs

| Task | Owner |
|---|---|
| Confirm shared `CoreApp` session operations are safe with concurrent tabs; serialize mutations that must be single-flight and document | Agent |
| Make model/endpoint switch apply to the active tab's session and reflect in that tab's header | Agent |
| Make session sidebar in each workspace show saved sessions and open one in a new tab or active tab (define click behaviour: open in active tab, `Cmd/Ctrl+click` new tab) | Agent |
| Window title reflects active tab/session and running state | Agent |

## Wave 3 — Product decisions in code

### GUI as default interactive mode

| Task | Owner |
|---|---|
| Flip bare `hilo` (interactive) to launch GUI; keep `--gui` as explicit alias | Agent |
| Keep `--tui` for the Ratatui client; decide and implement line-client flag/removal per your answer | Agent |
| Add graceful fallback to TUI (or clear error with hint) when no display/session exists (SSH, headless CI, `HILO_NO_GUI=1`) | Agent |
| Keep non-interactive paths unchanged: `--print`, `--list-sessions`, `session/auth/desktop/trace` subcommands | Agent |
| Update CLI help text, README install/launch sections, config/development docs, and CLI tests | Agent |
| Verify fresh run with no flags opens GUI; headless run does not hang | Both |

### External editor only

| Task | Owner |
|---|---|
| Add `shared` external-editor capability: resolve `$HILO_EDITOR` / `$VISUAL` / `$EDITOR`, else OS default opener (`open` macOS, `xdg-open` Linux, Windows shell open); support `file:line` style args for common editors (`code -g`, `nvim +line`, etc.) | Agent |
| Expose "Open in editor" actions on file paths in tool cards, diffs, and `@file` mentions; report failures in status bar | Agent |
| Do not add in-app file viewer/editor; remove file-viewer items from prior plan | Agent |
| Verify open-in-editor works on all three OSes with and without `$EDITOR` set | You |

## Wave 4 — Native desktop foundation (all 3 platforms)

| Task | Owner |
|---|---|
| Persist window bounds/maximized, active tab session ids, sidebar width/open, last panel per project in Hilo's existing data/config dir | Agent |
| Native menus: macOS app menu + standard Edit/View/Window/Tabs menus; Linux/Windows in-window or native menu equivalents; all items map to existing actions | Agent |
| Background running indicator + opt-in OS notifications (macOS/Linux/Windows backends) for tasks/turns when window unfocused | Agent |
| Window minimum size, focus traversal, IME composition and dead keys on all three platforms | Agent |
| Platform shortcut abstraction (`Cmd` macOS, `Ctrl` Linux/Windows) and shortcut conflict audit across menus/composer/text editing | Agent |
| App icon set (`.icns`, PNG set, `.ico`) — I can generate placeholders; you supply/approve final artwork | Both |
| Verify IME, dead keys, clipboard, drag-drop, scaling/multi-monitor on real machines for each platform | You |

## Wave 5 — Theme, typography, accessibility

| Task | Owner |
|---|---|
| Replace hardcoded colors with GUI theme driven by Hilo theme settings (`dark`, `light`, `high_contrast`, custom overrides); share semantic tokens with TUI where sensible | Agent |
| Font settings: UI/mono family, font size, zoom shortcuts, HiDPI; platform fallback stacks (Menlo/SF Mono, DejaVu/JetBrains, Consolas/Cascadia) | Agent |
| Selectable transcript text with copy; focus rings; accessible labels/roles on controls | Agent |
| Live theme preview in Settings panel; no new settings store | Agent |
| Sign off theme appearance/contrast and font defaults per platform | You |

## Wave 6 — Interaction and content depth

| Task | Owner |
|---|---|
| Transcript: click-to-expand tool cards/reasoning, hover actions (copy reply, copy code, fork from here), code-block context menu (copy, open in editor) | Agent |
| Syntax highlighting for fenced code with language label and copy button | Agent |
| Inline unified diffs for edit/write approvals and tool results; per-file "open in editor" | Agent |
| Render images returned by tools/screenshots in transcript | Agent |
| Composer: multiline growth with max height/scroll, visible send/stop/queue buttons | Agent |
| Drag-and-drop files into window to insert `@file` mention or attach | Agent |
| Paste image/screenshot as attachment (blocked on your approval of core attachment contract) | Agent (after approval) |
| Sidebar: click open, hover actions (rename, fork, delete), context menu, live session search | Agent |
| Panels: clickable controls while preserving keyboard paths; convert Sessions/Settings/Tasks/Git to resizable panes where it improves flow; keep Approvals/Questions/Rename/destructive confirms modal | Agent |
| Mouse-only QA: complete a full session (browse, chat, approve, inspect diff, copy code, open in editor, switch model) | Both |

## Wave 7 — Cross-platform packaging and release

| Task | Owner |
|---|---|
| macOS: `.app` bundle + `.dmg`, Info.plist, icons; signing/notarization script + CI secrets docs | Agent |
| Linux: AppImage and/or `.tar.gz` + `.desktop` entry + icon; required runtime library docs (Wayland/X11) | Agent |
| Windows: installer (MSI/NSIS) or portable zip, icon, PATH/shortcut; Authenticode signing script | Agent |
| CI matrix for `fmt`, `clippy`, `test`, and build artifacts on macOS, Ubuntu, Windows | Agent |
| Keep source self-update working cross-platform, or replace with packaged-release update check + explicit restart action; non-blocking UI (`hilo_core::update` reuse where possible) | Agent |
| Startup diagnostics dialog/status for window creation or desktop-permission failures; logs in Hilo data dir | Agent |
| Write `docs/guides/gui.md` (install per OS, key map, tabs, panels, external editor); update README with screenshots | Agent |
| Provide Apple Developer + Windows signing credentials and CI secrets | You |
| Sign/notarize builds; confirm macOS Gatekeeper, Windows SmartScreen, Linux launch work | You |
| Clean-machine install, launch, and update test on each OS | You |
| Approve docs/release notes; create release tag and publish artifacts | You |

## Guardrails to check on every change

| Task | Owner |
|---|---|
| GUI stays presentation-only: no agent/provider/session/tool behaviour changes; new presentation needs extend `AgentUi`/core contracts first | Agent |
| Every tool call still passes core permission layer; GUI only answers decisions | Agent |
| No GUI-only session/config store; reuse Hilo files | Agent |
| No live provider calls in tests; mock provider pattern | Agent |
| Feature boundaries respected: `shared` has no feature deps; features don't import each other except `workspace → search`; `app` routes cross-feature actions | Agent |
| `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` green | Agent |

## Tasks only you can do (summary)

1. Confirm crate/package names, line-client fate, reasoning shortcut rebind, and attachment contract approval.
2. Review and land the existing uncommitted changes; provide final icon artwork.
3. Real-device QA per platform: IME, clipboard, drag-drop, multi-monitor/HiDPI, notifications, external editor.
4. Provide Apple/Windows signing credentials and CI secrets; sign and verify artifacts.
5. Sign off themes, docs, release notes; tag and publish releases.
6. Verify clean-machine install/launch/update on macOS, Linux, Windows.
