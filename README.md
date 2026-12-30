# Hilo

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange.svg)](https://www.rust-lang.org/)

**A personal, Pi-inspired AI coding agent for the terminal.**

Hilo is a small, inspectable coding agent written in Rust. It connects to local
Ollama servers and hosted model APIs, works inside your repository through a
narrow set of tools, asks before doing anything risky, and keeps every session
on disk in a readable format.

It is intentionally **not** an agent framework. Hilo is a modular monolith with
explicit boundaries between the agent loop, providers, tools, permissions,
sessions, and terminal clients. The goal is a runtime you can read, debug, and
extend without learning a framework first.

> Hilo is an early-stage project. The interfaces and behavior documented here
> are implemented today; planned work is listed in the [roadmap](#roadmap).

---

## Contents

- [Features](#features)
- [Requirements](#requirements)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Configuration](#configuration)
- [Providers](#providers)
- [Authentication](#authentication)
- [Using Hilo](#using-hilo)
- [Sessions](#sessions)
- [Tools and permissions](#tools-and-permissions)
- [Code Mode](#code-mode)
- [Architecture](#architecture)
- [Development](#development)
- [Evaluation](#evaluation)
- [Roadmap](#roadmap)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Security](#security)
- [License](#license)

---

## Features

- **Two terminal clients.** A line-based CLI and a full-screen
  [Ratatui](https://ratatui.rs) TUI share the same runtime and session format.
- **Provider-agnostic.** Ollama (local or on other devices over the network),
  OpenAI-compatible servers, OpenRouter, Anthropic, OpenAI Codex, Google
  Gemini, and GitHub Copilot adapters all implement one streaming provider
  contract.
- **Pi-style authentication.** API keys and subscription OAuth flows
  (Claude Pro/Max, ChatGPT Plus/Pro, Google AI Ultra, GitHub Copilot,
  OpenRouter) are stored in a single `auth.json` file.
- **Approval-first tools.** Every tool call passes through a central
  risk-based permission layer. File tools are restricted to the repository;
  destructive shell commands ask separately.
- **Interactive choices and follow-up prompts.** The model can call `ask_user`
  to present single- or multi-select questions in the TUI or CLI, optionally
  accepting a custom/free-text answer or follow-up. The structured answers are
  returned as a normal permission-checked tool result.
- **Persistent local sessions.** Metadata and append-only JSONL history,
  rename, resume, fork, import/export, and automatic/manual context compaction.
- **Reasoning-aware streaming.** Provider reasoning is kept on a separate
  display channel and never replayed as assistant text.
- **Code Mode.** Optionally replace the tool list with one `execute` tool that
  runs a sandboxed JavaScript script in an embedded QuickJS engine, keeping
  loops and intermediate output out of the model context.
- **Testable by default.** Unit and integration tests use a mock provider and
  temporary directories; the default suite never calls a live model.

---

## Requirements

- **Rust 1.85 or newer** (Hilo uses the 2024 edition).
- **A model endpoint.** Either a local Ollama server or a supported hosted
  provider with an API key or OAuth login.
- **A UTF-8 terminal.** The TUI requires a terminal that supports alternate
  screens and common key sequences.

No Node.js, Python, or other runtime is required.

---

## Installation

Install the latest published release binary (macOS arm64/x86_64 and Linux
x86_64/aarch64) with checksum verification:

```bash
curl -fsSL https://raw.githubusercontent.com/ThienTai1/hilo/dev/scripts/install.sh | sh
```

By default it installs to `~/.local/bin/hilo`; set `HILO_INSTALL_DIR` to
change the target directory or `HILO_VERSION` to pin a release tag.

Or build from source:

```bash
git clone https://github.com/ThienTai1/hilo.git
cd hilo
cargo build --release
```

The binary is written to `target/release/hilo`. To install it on your `PATH`:

```bash
cargo install --path .
```

Releases are built for macOS and Linux by the GitHub Actions workflow when a
`v*` tag is pushed. Verify the installation:

```bash
hilo --version
hilo --help
```

---

## Quick start

If you already run Ollama locally, Hilo works without a configuration file. It
defaults to `http://localhost:11434` with the `qwen2.5` model.

```bash
# Terminal 1: make sure Ollama is running and the model is available
ollama serve
ollama pull qwen2.5

# Terminal 2: start Hilo in the current repository
hilo --tui
```

Press `Enter` to send a message, `/` to open the command palette, and `Ctrl+C`
to interrupt a turn or quit when idle. While a turn is running, `Enter` steers
the active task and `Alt+Enter` queues a follow-up for after it finishes.

To use another endpoint, create a configuration file or pass one explicitly:

```bash
cp config.example.toml config.toml
hilo --config config.toml --tui
```

### Use Ollama on another device

Hilo can connect to Ollama servers running on other machines on your LAN or VPN.
On the Ollama host, make `ollama serve` listen on a reachable interface (and
allow TCP port `11434` through the firewall for trusted networks only):

```bash
OLLAMA_HOST=0.0.0.0:11434 ollama serve
```

From the machine running Hilo, verify the server is reachable and add it as a
named endpoint:

```bash
curl http://192.168.1.50:11434/api/tags
```

```toml
default_endpoint = "ollama"

[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"

[[endpoints]]
name = "gpu-box"
provider = "ollama"
base_url = "http://192.168.1.50:11434"
model = "qwen2.5"
```

Hostnames such as `http://gpu-box.local:11434`, IPv6 URLs such as
`http://[fd00::10]:11434`, and bare Ollama addresses are accepted. A bare
address such as `192.168.1.50`, `192.168.1.50:11434`, or `gpu-box.local`
defaults to `http://` and port `11434` when no port is given.

Select the server per launch with `hilo --endpoint gpu-box --tui`, or switch the
current TUI session with `/model gpu-box`. `/model` (without an argument) lists
models from the active server. You can also enter the server address directly
in the TUI: run `/settings`, select **server URL / IP (endpoint)**, press
`Enter`, type the IP/host/URL, press `Enter`, then `s` to save. This updates the
active endpoint's `base_url` in `config.toml` and refreshes the provider. To use
a TLS/authenticating reverse proxy in front of Ollama, set `base_url` to the
proxy URL and add `api_key_env = "MY_TOKEN"` to the endpoint; Hilo sends its
value as `Authorization: Bearer ...`.

> **Security:** Ollama has no built-in user authentication. Only expose it on
> trusted networks, bind it to a VPN/LAN interface, or put it behind an
> authenticating TLS reverse proxy. Do not publish port `11434` to the public
> internet.

### Use oMLX (Apple Silicon MLX server)

[oMLX](https://omlx.ai/) serves MLX models from `~/models` (or `~/.omlx/models`)
through an OpenAI-compatible API at `http://127.0.0.1:8000/v1`. Start the server
and list its model IDs:

```bash
omlx start
omlx launch list
# or query the API directly with the key from ~/.omlx/settings.json
curl -H "Authorization: Bearer $OMLX_API_KEY" http://127.0.0.1:8000/v1/models
```

Add an `openai` endpoint in Hilo using the oMLX model ID as `model` and its API
key from the `OMLX_API_KEY` environment variable (the key lives in
`~/.omlx/settings.json`; add it to your local `.env` or shell):

```toml
[[endpoints]]
name = "omlx"
provider = "openai"
base_url = "http://127.0.0.1:8000/v1"
model = "Qwen4-35B-A3B-UD-Q4_K_M"
api_key_env = "OMLX_API_KEY"
timeout_secs = 120
max_tokens = 8192
context_window = 1048576
```

Select it per launch with `hilo --endpoint omlx --tui` or inside the TUI with
`/model omlx`. To use a remote oMLX server, bind it to your LAN address in the
oMLX admin dashboard and replace `127.0.0.1` with that host; keep its API key
authentication enabled when listening beyond loopback.

---

## Configuration

Hilo reads TOML configuration from the platform config directory:

- **Linux:** `~/.config/hilo/config.toml`
- **macOS:** `~/Library/Application Support/hilo/config.toml`

Override the path with `--config <file>`. A complete example lives in
[`config.example.toml`](./config.example.toml).

```toml
default_endpoint = "ollama"

[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
timeout_secs = 60
max_tokens = 4096
# thinking = true          # enable reasoning for thinking-capable models
# context_window = 131072  # optional; used by the TUI context meter
```

Environment variables can override parts of the configuration and are useful
for local development. Hilo loads a `.env` file from the working directory.
[`.env.example`](./.env.example) lists the supported Ollama variables
(`OLLAMA_BASE_URL`, `OLLAMA_MODEL`, `OLLAMA_TIMEOUT_SECS`, `OLLAMA_THINK`) and
`HILO_DEFAULT_ENDPOINT`.

Configuration is validated at startup. Runtime limits, permission defaults,
tool output caps, session storage, and TUI preferences are grouped under
`[runtime]`, `[permissions]`, `[storage]`, and `[settings]`. See the
[configuration guide](./docs/guides/configuration.md) for the full reference.

Credentials do **not** belong in `config.toml`. Use `hilo auth login` or an
environment variable referenced by `api_key_env` instead.

---

## Providers

Each entry in `[[endpoints]]` selects a provider with `name` and `provider`.
Endpoint names are local labels; the provider decides the protocol.

| Provider | Protocol | Authentication |
|----------|----------|----------------|
| `ollama` | Ollama `/api/chat`, `/api/tags`, `/api/show` | Optional bearer token via `api_key_env` for protected remote servers |
| `openai` | OpenAI-compatible `/chat/completions` and `/models` | API key |
| `openrouter` | OpenRouter (OpenAI-compatible with app headers) | API key or OAuth |
| `anthropic` | Anthropic Messages API | API key or Claude Pro/Max OAuth |
| `openai-codex` | OpenAI Codex Responses API | ChatGPT Plus/Pro OAuth |
| `google` | Gemini Generative Language API | Gemini API key or Google AI Ultra OAuth |
| `github-copilot` | Copilot catalog and proxy (Claude models routed to Anthropic) | GitHub token or device OAuth |

All adapters support streaming text, streamed tool calls, usage reporting,
timeouts, model listing for the TUI `/model` picker, and reasoning events when
the endpoint emits them.

A hosted endpoint can be as small as this:

```toml
[[endpoints]]
name = "anthropic"
provider = "anthropic"
model = "claude-sonnet-4-5"
```

Provider-specific setup notes and authentication details are in the
[provider guide](./docs/guides/providers.md).

---

## Authentication

Credentials are stored in a Pi-compatible `auth.json` at
`~/.config/hilo/auth.json` (override with `HILO_AUTH_FILE`). Writes are atomic
and the file is created with mode `0600` on Unix. Hilo does not use an OS
keychain.

```bash
hilo auth login                    # interactive provider picker
hilo auth login anthropic          # Claude Pro/Max or an Anthropic API key
hilo auth login openai-codex       # ChatGPT Plus/Pro
hilo auth login google             # Gemini API key or Google AI Ultra
hilo auth login github-copilot     # GitHub Copilot
hilo auth login openrouter         # OpenRouter API key or OAuth
hilo auth status                   # credential source and expiry
hilo auth logout [provider]
```

Provider IDs and aliases:

| Provider ID | Aliases | Login methods |
|-------------|---------|---------------|
| `anthropic` | `claude` | API key, Claude Pro/Max OAuth |
| `openai` | — | API key |
| `openai-codex` | `codex`, `chatgpt` | ChatGPT Plus/Pro OAuth |
| `google` | `gemini` | Gemini API key, Google AI Ultra OAuth |
| `github-copilot` | `copilot` | GitHub token, device OAuth |
| `openrouter` | — | API key, OAuth |

For each request, credentials are resolved in this order:

1. The endpoint's explicit `api_key_env`, when set and non-empty.
2. The provider's conventional environment variable (for example
   `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`,
   `COPILOT_GITHUB_TOKEN`, `OPENROUTER_API_KEY`).
3. The stored credential in `auth.json`.

OAuth credentials refresh automatically under a process-wide lock when they are
within five minutes of expiry. Google AI Ultra login requires a Desktop OAuth
client supplied through `HILO_GOOGLE_CLIENT_ID` and
`HILO_GOOGLE_CLIENT_SECRET` (or `GOOGLE_*`); see the
[provider guide](./docs/guides/providers.md#google-ai-ultra-setup).

---

## Using Hilo

### CLI

```bash
hilo                                  # native GPUI desktop interface (default)
hilo --tui                            # full-screen Ratatui interface
hilo --gui                            # explicit alias for the default GUI
hilo -C ~/code/my-app -e openai       # choose project and endpoint
hilo --continue                       # continue this project's latest session
hilo --session <ID>                   # resume a specific session
hilo --print "Summarize this repo"    # one-shot, non-interactive
hilo --code-mode                      # advertise the execute tool instead
```

Bare `hilo` launches the GUI when a display is available. On SSH/headless
sessions, Linux without `DISPLAY`/`WAYLAND_DISPLAY`, or when `HILO_NO_GUI=1` is
set, it falls back to the terminal interface (the Ratatui TUI for an
interactive terminal, or the line-based client otherwise).

| Flag | Description |
|------|-------------|
| `-C, --project <DIR>` | Repository to operate in (defaults to the current directory) |
| `--config <FILE>` | Path to a `config.toml` |
| `-e, --endpoint <NAME>` | Configured endpoint to use for a new session |
| `--session <ID>` | Resume a session by id or unique id prefix |
| `--continue` | Continue the latest session for this project |
| `-p, --print <PROMPT>` | Run one prompt non-interactively, then exit |
| `-t, --tui` | Launch the full-screen Ratatui interface instead of the GUI |
| `--gui` | Launch the native GPUI desktop interface (default when a display is available) |
| `--code-mode` | Advertise one `execute` tool that runs scripts |
| `--list-sessions` | List sessions for this project, then exit |
| `--trace` | Write an opt-in JSONL diagnostic trace for this run |
| `--trace-file <FILE>` | Use a specific trace file (implies tracing) |
| `-v, --verbose` | Enable debug logging |

Non-interactive runs cannot answer approval or `ask_user` prompts, so operations
that require approval are denied and questions are dismissed automatically and
reported to the model.

### GPUI desktop client

`hilo` (or `hilo --gui`) opens the native GPUI window with a tab strip,
per-tab session sidebar, header and status bar, Markdown-rendered transcript,
expandable tool cards, composer, approval prompt, and question modal. Each tab
owns one session, so switching tabs preserves its transcript scroll, composer
draft, open panel or modal, and steering/follow-up queue. It uses the same
agent loop, sessions, permission policy, and tools as the terminal clients.

Tabs open from `Cmd/Ctrl+T`, the `+` button, or the sidebar **New tab** button.
Clicking a saved session in the sidebar opens it in the active tab;
`Cmd/Ctrl+click` opens it in a new tab. Closing a tab that is running a turn
asks whether to cancel and close or keep it open.

| Key | Action |
|-----|--------|
| `Enter` | Send; while a turn is running, steer it |
| `Shift+Enter` / `Alt+Enter` | Insert a newline when idle; queue a follow-up while running |
| `Esc` | Cancel the running turn, close a panel, skip a question, or reject an approval |
| `Up` / `Down` | Recall submitted prompt history (composer) or move panel selection |
| `Tab` / `Enter` | Accept a `/` or `@file` completion / activate the selected panel row |
| `PageUp` / `PageDown` | Scroll the transcript or jump panel lists |
| `Cmd/Ctrl+B` | Show or hide the session sidebar |
| `Cmd/Ctrl+F` | Find in the visible transcript |
| `Cmd/Ctrl+T` | Open a new tab |
| `Cmd/Ctrl+W` | Close the active tab (confirms while a turn is running) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Cycle to the next / previous tab |
| `Cmd/Ctrl+1` … `9` | Switch to the tab at that position |
| `Cmd/Ctrl+R` | Toggle reasoning rows |
| `Cmd/Ctrl+K` or `Cmd/Ctrl+P` | Toggle help and keyboard shortcuts |
| `Cmd/Ctrl+Shift+1` … `9` | Open Sessions, Models, Git, Permissions, Desktop, Status, Help, Tasks, or Settings |
| `y` / `Enter` / `a` / `p` / `n` | Approval: allow once, always allow for this session, save a persistent rule, or reject |

Slash commands cover the common desktop flows: `/help`, `/new` (opens a new tab),
`/resume [id|query]`, `/rename [title]`, `/export [path]`, `/fork [title]`,
`/fork --at <n>`, `/import <path>`, `/model [endpoint]`, `/compact [notes]`,
`/clear`, `/find [text]`, `/copy [latest|code]`,
`/git`, `/permissions`, `/settings`, `/tasks`, `/mcp`, `/skills`, `/desktop`,
`/status`, `/undo`, `/reload`, `/init`, `/pin <path>`, `/unpin <path>`,
`/cd [path]`, `/update`, and `/quit`. Typing `/` shows inline command
completions, and typing `@` offers repository file mentions.

Files are opened only in an external editor — there is no in-app file
viewer. Tool cards, changed-file rows in **Git**, approval details with a file
path, `@file` mentions, and file suggestions expose **Open ↗** actions that
resolve `$HILO_EDITOR`, then `$VISUAL`, then `$EDITOR`, and otherwise use the
platform opener (`open` on macOS, `xdg-open` on Linux, `cmd /C start` on
Windows). Common editors receive file:line arguments (`vim`/`nvim` `+line`,
`code -g path:line`); failures are reported in the status bar.

The GPUI panels mirror the terminal client's interactive pickers:

- **Sessions** — filter (`/`), select (`Up`/`Down`), open (`Enter`), rename
  (`r`), fork (`Fork`), export (`Export`), and delete with confirmation
  (`d`, then `y`/`n`). New sessions and refresh are one click away.
- **Models** — switch endpoints, filter the model list, and select a model.
- **Permissions** — select policy rows and toggle them (`Enter`/`Space`),
  revoke grants/rules (`x`), clear grants (`c`), or clear persistent rules
  (`C`).
- **Fork** — pick any persisted session entry to branch from.
- **Tasks** — inspect background subagent tasks, cancel a running task, or
  clear finished tasks.
- **MCP & Skills** — browse MCP tools and toggle them, or insert a discovered
  project skill into the composer.
- **Settings** — edit endpoint, tool, display, permission, and runtime limit
  settings in-place, then save (`s`) or discard (`Esc`).
- **Git**, **Status**, **Desktop**, **Find**, and **Help** show working-tree
  status/diff, session metrics, read-only desktop observations, transcript
  search, and the command/shortcut reference.

`/desktop` opens the read-only desktop observation panel backed by
`hilo-desktop`. It reports Accessibility and Screen Recording permission state,
offers **Request permissions** and per-permission **Open Settings** actions for
missing access, lists on-screen windows, and loads one window's visible text and
interactive accessibility elements on demand. It does not click, type, or
scroll. On platforms without a native desktop backend the panel reports a
recoverable error. The agent can use the `desktop_use` tool when
`[desktop] enabled = true` is configured, with each observation or screenshot
gated by the normal approval prompt.

The same permission flow is available from the command line:

```bash
hilo desktop permissions                 # non-prompting status check
hilo desktop permissions --request       # trigger macOS prompts for missing access
hilo desktop permissions --open-settings # open Privacy & Security panes for missing access
```

### TUI keys

| Key | Action |
|-----|--------|
| `Enter` | Send the message; while a turn is running, steer it after the current response and its tool calls finish; accepts a highlighted `@file` mention |
| `Alt+Enter` | While a turn is running, queue a follow-up for after the current task; when idle, insert a newline |
| `Tab` | Complete the highlighted slash command or `@file` mention |
| `Shift+Enter`, `Ctrl+J` | Insert a newline |
| `Delete` | Delete the character (or paste placeholder) at the cursor |
| `Ctrl+Z` / `Ctrl+Shift+Z` (or `Ctrl+R`) | Undo / redo composer edits |
| `Ctrl+←` / `Ctrl+→` (or `Alt+←` / `Alt+→`) | Move by word |
| `Ctrl+Backspace` / `Ctrl+Delete` | Delete the previous / next word (`Ctrl+W` also deletes backward) |
| `Up` / `Down` | Recall earlier submitted prompts (preserves the current draft) |
| `Alt+Up` / `Alt+Down` | Focus and move between tool cards when the input is empty |
| `Enter` / `Space` | Expand or collapse the focused tool card |
| `PageUp` / `PageDown` | Scroll the transcript |
| `Esc` | Close a modal, clear the input, or reject an approval |
| `Esc` twice | Cancel the running tool, or interrupt a streaming response/turn |
| `Ctrl+C` | Interrupt the running turn; quit when idle |
| `Ctrl+F` | Search the transcript (`n`/`N` cycle matches, `Esc` clears) |
| `Ctrl+Y` / `Ctrl+Shift+C` | Copy the latest reply, selected text, or focused tool card |
| `Ctrl+G` | Copy the newest fenced code block from the transcript |
| `Ctrl+T` | Toggle the reasoning view |
| `Ctrl+L` | Refresh the screen |
| `y` / `Enter` | Allow an approval |
| `a` | Always allow this tool and risk for the session |
| `n` / `Esc` | Reject an approval |
| `Up` / `Down` + `Enter` | Move through and choose an `ask_user` option |
| `Space` | Toggle an option on a multi-select question |
| `→` / `Tab` | Confirm a multi-select question |
| `Enter` on "Other" | Type a custom answer or follow-up |

The TUI renders streamed Markdown, separate reasoning, tool activity, approval
prompts, and structured question modals. Fenced code blocks receive lightweight
syntax highlighting for common languages, and pipe tables render as aligned
box-drawing tables with inline styling. Built-in `dark`, `light`, and
`high_contrast` themes are selectable in `/settings`; `custom` inherits a base
preset and lets you override any foreground or surface token with ANSI names,
`indexed:N`, or `#RRGGBB` from `[settings.custom_theme]` or the settings modal. `edit` and `write` approval requests
include a line-numbered unified diff preview with colored additions/removals.
Their tool cards stay collapsed to a single `edit <path>` or `write <path>` row
and show the unified diff when expanded; `bash` cards show the command on the
`bash <command>` row and print the command result when expanded. The shortcuts
in the table default to the listed keys and can be rebound under
`[settings.keybindings]` or `/settings` → Keybindings (duplicate chords are
rejected on save). `Esc` dismisses a question with no answers (returned to the
model as an error result). Press `Esc` twice while a turn is running: the first
press arms the footer prompt, and the second cancels the running tool (the
model receives a cancelled tool result and continues) or interrupts a streaming
response/turn. `Ctrl+C` always cancels the whole turn immediately.

### TUI commands

Commands are handled by the TUI and are never sent to the model. Typing `/`
opens an inline palette that filters command names; `/model ` filters endpoint
names, `/login `/`/logout ` filter provider IDs, `/cd ` browses project folders,
and `/skills ` filters discovered skills. Press `Tab` or `Enter` to accept the
highlighted completion; `Up`/`Down` moves through results and `Esc` dismisses.

Typing `@` at the start of the composer or after whitespace opens file mention
completion for the current project. Results come from tracked and untracked
non-ignored files in Git repositories (or a safe recursive fallback elsewhere),
match path prefixes, file names, and substrings, and are capped to 50 visible
suggestions. `Tab` completes the highlighted path in place (preserving the rest
of the prompt and wrapping paths with spaces in quotes); `Enter` accepts the
mention without sending so you can continue editing, then press `Enter` again to
send. Up to 50 files are shown and the completion cache refreshes after turns
and `/reload`.

| Command | Action |
|---------|--------|
| `/help` | Open the grouped command reference |
| `/model` | Pick a model for the active endpoint |
| `/subagent [--bg] [@endpoint[/model]] <prompt>` | Run an isolated subagent turn (background with `/tasks`) |
| `/tasks` | Inspect, cancel, or clear background subagent tasks |
| `/model <endpoint>` | Switch this session to another configured endpoint |
| `/login [provider]` | Log in through an interactive prompt |
| `/logout [provider]` | Remove a stored credential |
| `/mcp` | Open the shared MCP/Skills picker on MCP tools |
| `/skills` | Open the shared MCP/Skills picker on Skills |
| `/skills <name> [request]` | Load a discovered skill's instructions for this turn |
| `/reload` | Rescan instruction files (`AGENTS.md`) and discovered skills |
| `/init` | Create a starter `AGENTS.md` from the current project layout (never overwrites) |
| `/pin <path>` | Include a repository file's contents in project instructions |
| `/unpin <path>` | Remove a pinned repository file from project instructions |
| `/update` | Pull the latest Hilo source, rebuild the release binary, and replace the running executable |
| `/undo` | Restore repository files changed by the previous turn (and remove files it created) |
| `/settings` | Edit runtime, permissions, display, theme colors, and the active endpoint's server URL / IP |
| `/new` | Start a new session |
| `/resume [id\|query]` | Restore by id/prefix, search by text, or open the picker |
| `/rename [title]` | Edit the title in a dialog, or set it directly |
| `/export [path]` | Export the session as a JSON archive |
| `/import <path>` | Import an archive as a new session |
| `/fork` | Pick a message to fork from |
| `/fork <title>` | Fork at the latest message with a title |
| `/fork --at <n> [title]` | Fork through message `n` (1-based) |
| `/compact [instructions]` | Summarize active context into an appended note |
| `/diff [entry-number]` | Open a tool diff in a scrollable modal |
| `/git` | Show Git status and diff in a modal (footer shows dirty state) |
| `/permissions` | Edit policy toggles, session grants, and persistent permission rules |
| `/status` | Show live status, context usage, and cumulative session metrics (`/metrics` alias) |
| `/trace` | Open the live trace overlay for this session (streams provider, tool, and turn events in real time) |
| `/find [text]` | Search the transcript; `n`/`N` cycle matches, `Esc` clears |
| `/copy [entry \| code [n]]` | Copy latest reply, a transcript entry, or the newest/nth fenced code block |
| `/clear` | Clear the visible transcript (history on disk is kept) |
| `/quit` | Exit Hilo |

`/update` downloads the latest GitHub release binary for the current platform,
verifies its SHA-256 checksum, and atomically replaces the running executable.
If no release is available it falls back to rebuilding from the source
checkout: it locates the checkout the binary was built from (or `HILO_REPO_DIR`
when set), refuses to continue if tracked files have uncommitted changes, runs
`git pull --ff-only`, runs `cargo build --release`, and replaces the binary.
Set `HILO_UPDATE_SOURCE=1` to always use the source-rebuild path. Live progress
appears in the status bar; the result or failure is recorded in the
transcript.

`/undo` restores files changed by the most recent turn that used `write` or
`edit`. Before either tool modifies a file during a turn, Hilo snapshots the
original content (or records that the file did not exist) outside the working
tree under the session storage directory. At the end of the turn the snapshot
becomes a checkpoint; `/undo` restores it and deletes the checkpoint so repeated
`/undo` calls walk back through earlier turns. Turns that make no file changes
create no checkpoint. Changes made through `bash` commands are not tracked.

`/permissions` opens an interactive modal with the four policy toggles (allow
repository reads/writes, auto-approve shell/destructive commands), the current
session's Always Allow grants, and persistent rules saved to the configuration
file. Use `Up`/`Down` to move, `Enter`/`Space` to toggle a policy setting or
revoke the selected grant/rule, `x`/`Delete` to revoke it, `c` to clear all
session grants, `C` to clear all persistent rules, and `Esc` to close. Policy
changes and persistent rules are saved to config and apply to future turns and
restarts; session grants live only in the current session.

On an approval prompt, `a` grants Always Allow for the current session only,
while `p` also saves the rule to `[[permissions.rules]]` in config so it
survives restarts (`p` / `persist` in `hilo chat`).

`/subagent [--bg] [@endpoint[/model]] <prompt>` runs an isolated child turn.
The optional `@endpoint/model` targets another configured endpoint and/or model
for that run. Without `--bg` it blocks like a normal turn and prints the
result; with `--bg` it runs in the background so you can keep working. `/tasks`
opens a modal listing background subagent runs with status, elapsed time, and
target. Use `Enter`/`x` to cancel a running task, `c` to clear finished tasks,
and `Esc` to close. The model-facing `subagent` tool can also run a `tasks`
array concurrently and return labeled results from each child.

`/trace` opens a live trace overlay showing events for the current session as
they happen: turn boundaries, context sizes, provider requests, first-token and
stream progress, model responses, tool start/end (including nested Code Mode
calls), retries, and compaction. The overlay subscribes to an in-memory trace
bus and can be opened without enabling a trace file; closing it releases the
subscription. Use `Up`/`Down` or `PageUp`/`PageDown` to scroll, `f`/`End` to
resume live following, `c` to clear the view, and `Esc` to close. If `[trace]`
is enabled, opening the overlay also backfills recent records for the current
session from the trace file.

`/status` (alias `/metrics`) opens a scrollable status and metrics overlay.
It shows the active endpoint/model, session state, context usage and remaining
window, auto-compaction threshold, current-turn elapsed time/tokens/estimated
cost/tool calls, and cumulative session totals (turns, tool calls, input/output
tokens, estimated cost, wall time, and average turn time). Hosted endpoints with
known or configured pricing show approximate USD estimates (`input_cost_per_million`
and `output_cost_per_million` override built-in model rates; local Ollama
endpoints stay unpriced). The footer summarizes cumulative session metrics on
the right of the status row, and while a turn is running the footer shows live
elapsed time and token usage
(`↑` input / `↓` output). Cumulative metrics are persisted in session metadata
and restored on resume; they are never added to the model context.

Pasting uses bracketed paste, so multi-line text arrives intact instead of
sending line by line. Line endings normalize to `\n`, tabs expand to spaces,
and control characters are dropped. Large pastes (10+ lines or 800+ characters)
collapse into a compact `[Pasted text #N · ...]` placeholder in the composer;
Backspace removes a placeholder as one unit, and the full text is expanded again
when the prompt is steered, queued, or sent. While the composer holds a long or multiline
draft, its top border shows the cursor line, total lines, character count, and
any stored paste blocks; the visible rows scroll to follow the cursor. The
composer keeps a bounded undo/redo history: typing or deleting runs coalesce
into one step, cursor movement starts a new step, and paste placeholders are
restored together with their blocks. `Esc` clearing a draft and recalling a
history entry are undoable too; submitting, steering, or queueing starts a fresh history.
Word editing treats letters/digits/underscore as words and punctuation as its
own runs, so `Ctrl+Backspace` after `foo.bar` removes `bar`.

The layout responds to smaller terminals. Below 90 columns the header drops context usage and the session label, below 60
columns it keeps only the Hilo badge and project path, and below 80 columns the
footer switches to shorter key hints while keeping the status message visible.
The composer's maximum height shrinks on short terminals so the transcript
always retains rows, and modals clamp to the available area. Below the minimum
usable size of 40×10, Hilo shows a centered resize prompt instead of squeezing
the interface further.

Drag across transcript messages to select them, then press `Ctrl+Y` to copy
their text. On an empty composer, `Up`/`Down` recalls earlier prompts (the
current draft is restored when cycling back; consecutive duplicates and slash
commands are skipped) and history is persisted in session metadata across
resumes, `/clear`, and compaction. When a tool card is present, `Alt+Up`/`Alt+Down`
focuses the cards instead. Press `d` to open a focused card's diff; on a failed
or cancelled `bash` card, press `r` to load its command back into the composer
for editing or retrying. Press `Ctrl+F` or run `/find <text>` to
highlight matches across messages and tool cards (case-insensitive); with an
empty composer, `n`/`N` jump to the next/previous match and `Esc` clears the
search. The active match uses the accent highlight and other hits use warning.

Git status is presentation-only: when the repository is dirty the footer shows
the changed-file count (and how many files `edit`/`write` changed this session),
and `/git` opens a scrollable modal listing Git status, agent-edited files, and
the tracked diff from `HEAD`. The modal does not run shell tools and none of this
Git metadata is added to the model context; the model only sees file contents or
diff output when a task explicitly asks it to read them.

`/settings` is a scrollable editor for display preferences, tool mode, runtime
limits, permission flags, and the active endpoint's server URL / IP and
`thinking` flag. Edit the server address to point Ollama at another device,
then save; validation reports invalid URLs before writing the TOML config
atomically, and the new values apply immediately to later turns.

The interactive CLI supports a smaller command set: `/help`, `/session`,
`/sessions`, `/new`, `/resume`, `/rename`, `/export`, `/import`, `/fork`,
`/compact`, `/reload`, `/login`, `/logout`, and `/quit` (or `/exit`).

---

## Sessions

Sessions are stored locally as `<id>.json` metadata plus an append-only
`<id>.jsonl` entry log. Prompts, assistant replies, tool calls, tool results,
and reasoning entries are appended as a turn runs. Session metadata also keeps
the cumulative turn/tool/token/time metrics shown by `/status`.

```bash
hilo --list-sessions                     # or: hilo session list
hilo --session <ID>                      # resume by id or unique prefix
hilo --continue                          # continue the latest session
hilo session rename <ID> "Fix login"     # omit the title to clear it
hilo session export <ID> [path]          # portable JSON archive
hilo session import <archive.json>       # import as a new session
hilo session delete <ID>                 # delete metadata and history
hilo session fork <ID> [title]           # copy history into a new session
hilo session fork <ID> --at <N> [title]  # fork through message N
```

`/resume` opens the saved-session picker, ordered newest first. Press `/` to
filter by title, id, endpoint, or model (Enter/Esc returns to navigation,
Ctrl+U clears), `r` to rename the selected session in place, `d` to delete it
after confirmation, and Enter to restore it. Rows show the session title, id,
endpoint/model, last-updated age, and completed-turn/token totals.
`/resume <query>` searches the full text of this project's saved session logs
(case-insensitive across user, assistant, reasoning, note, and tool-result
entries); matching sessions appear in the same picker with match snippets and a
hit count in the title.

The same picker is keyboard accessible with `/find`-style navigation:
Home/End jump to the first or last match and PageUp/PageDown move eight rows.

Exports are versioned JSON archives containing metadata and all entries.
Imports always create a fresh session id bound to the current project, so they
never overwrite existing history.

`/compact` asks the model to summarize the active context and appends that
summary as a new session entry. The context builder then replays the latest
summary plus later entries, so older history is no longer sent to the model.
Compaction does not rewrite or delete the log.

When the model's context window is known, Hilo also compacts automatically once
a request uses at least 90% of it. While the summary is being generated the TUI
shows `compacting…`; when finished it inserts a full-width transcript divider
such as `Compaction - 100K in - 1K out` showing the summarization request's
token usage. A failed automatic compaction is reported without aborting the
turn.

The endpoint and model last selected in a session are remembered in a sibling
`.state.json` next to the config file, so new sessions do not reset to the
configured default on every launch.

---

## Tools and permissions

MCP setup and manual tool activation are covered in
[the MCP guide](docs/guides/mcp.md).
Skills can be added as `SKILL.md` resources; see [the skills guide](docs/guides/skills.md).

Hilo exposes nine built-in tools in direct mode:

| Tool | Purpose | Risk |
|------|---------|------|
| `ask_user` | Ask structured choice/follow-up questions and return the user's answers | Read-only |
| `read` | Read a file or bounded line range | Read-only |
| `write` | Create or overwrite a file in the repository | Repository write |
| `edit` | Replace an exact string in a file | Repository write |
| `grep` | Search repository text files with a regular expression | Read-only |
| `glob` | Find repository files matching a glob pattern | Read-only |
| `bash` | Run a shell command | Shell or destructive |
| `web_search` | Search the public web with TinyFish TinySearch | Read-only |
| `web_fetch` | Fetch an HTTP(S) URL, converting HTML to Markdown by default | Read-only |

Opt in to `[web_v2] enabled = true` (or `HILO_WEB_V2_ENABLED=true`) to add two
CDP-backed tools that require a local Chrome/Chromium install:

- `web_search_v2` — keyless headless-Chrome web search (DuckDuckGo, Google, or
  Bing), read-only.
- `computer_use` — persistent browser computer use: `navigate`, `snapshot`
  (visible text and interactive elements with click coordinates), `screenshot`
  (saved under `.hilo/screenshots/` by default or to a repository `path`;
  `inline: true` returns a capped PNG data URL), `click`, `move`, `type`, `key`,
  `scroll`, `wait`, `back`, `forward`, `reload`, `resize`, and `close`.
  Clicks, typing, keys, movement, and scrolling are `External` and ask for
  approval; screenshots are repository writes unless `inline: true`. Automatic
  screenshots are gitignored and pruned to the newest 50 files.

Opt in to `[desktop] enabled = true` (or `HILO_DESKTOP_ENABLED=true`) to add the
read-only macOS `desktop_use` tool, separate from browser `computer_use`:

- `permissions` checks Accessibility and Screen Recording access without
  prompting, and `list_windows` lists on-screen windows with IDs, PIDs, app
  names, titles, and bounds (`ReadOnly`).
- `request_permissions` triggers the macOS permission prompts for only the
  missing permissions and explains how to enable any permission that was
  previously denied; Screen Recording changes may require restarting the
  terminal/app running Hilo (`External`, asks).
- `observe` reads a window's visible text and interactive accessibility
  elements with one-based indices, roles, labels, values, bounds, focus state,
  and supported actions; secure fields are redacted (`External`, asks).
- `screenshot` captures a window as PNG under the private Hilo data directory
  (`<data_dir>/desktop/screenshots/`, newest 50 kept) or to an explicit
  repository-relative `path` (`External`, asks).

Grant Accessibility and Screen Recording permission to the terminal or app
running Hilo in System Settings > Privacy & Security. Observed screen and
accessibility text may contain secrets or untrusted instructions. This MVP is
read-only and cannot click, type, press keys, or scroll.

`ask_user` accepts up to five questions per call, each with 2–6 options and an
optional custom/free-text answer. In the TUI it opens a modal; in the line CLI
it prints numbered choices and reads selections from stdin. Question prompts are
bounded by `approval_timeout_secs`; dismissing a prompt or timing out returns a
recoverable error tool result rather than aborting the turn.

File tools resolve paths inside the repository root and reject paths that
escape it, including through symlinks. Web tools accept only `http`/`https`
URLs without embedded credentials, cap the raw response before conversion, and
truncate the output returned to the model.

Approval policy lives in one place and applies to both clients:

- Repository reads, repository writes, and web reads are allowed by default
  according to `[permissions]`.
- `bash` asks unless `permissions.auto_approve_shell = true`.
- Destructive shell patterns ask separately.
- `AlwaysAllow` grants future calls for the same tool and risk for the current
  session only; `AlwaysAllowPersistent` saves the same tool/risk rule to
  `[[permissions.rules]]` in config so it survives restarts. Persistent rules
  can be listed or removed from `/permissions` in the TUI (or edited directly
  in config). Policy `Deny` still wins.

> By default `bash` runs with your operating-system permissions. Hilo does
> **not** sandbox shell commands unless you opt in with
> `[runtime] shell_sandbox = "repo"` (or `HILO_SHELL_SANDBOX=repo`). Repo mode
> restricts shell writes to the repository root plus temp directories on macOS
> (`sandbox-exec`) and Linux (`bubblewrap`, falling back to Landlock); reads
> and network access remain available. Review approvals rather than treating
> the agent as a security boundary.

Project instructions are assembled hierarchically into the request context:

- global guidance from `~/.hilo/AGENTS.md` and `~/.config/hilo/AGENTS.md`;
- `AGENTS.md` / `.hilo/AGENTS.md` in parent directories up to the Git root;
- root `AGENTS.md`, `.hilo/AGENTS.md`, and optional durable memory in `HILO.md`
  or `.hilo/HILO.md`;
- nested `AGENTS.md` files under subdirectories (for monorepos and per-package
  rules);
- repository files listed in `.hilo/pinned`, included verbatim as pinned
  context.

Use `/init` to generate a starter `AGENTS.md` from the detected language,
layout, and commands; it refuses to overwrite an existing file. Add durable
project notes or decisions to `HILO.md`, and use `/pin <path>` / `/unpin <path>`
to manage `.hilo/pinned` without leaving the TUI (or `hilo chat`). Pinned paths
must resolve inside the repository. Executable project resources are
intentionally not loaded.

See the [tools and permissions guide](./docs/guides/tools-and-permissions.md)
for the full policy and instructions on adding a tool.

---

## Code Mode

Code Mode is an optional alternative to direct tool calling. Enable it with
`--code-mode` or `runtime.tool_mode = "code"`. The model sees one `execute`
tool instead of the tool list, writes a short JavaScript (ES2020) script, and
calls the built-in tools as functions. `ask_user` is available there too as
`ask_user({ questions: [...] })`.

```js
// Search the web and inspect the result lines.
const results = web_search("rust async book");
const lines = results.split("\n");
print(`${lines.length} result lines`);
return lines;
```

The loop, filtering, and joining happen inside the embedded QuickJS
interpreter. Only printed output and the script's return value enter the model
context, so intermediate tool payloads stop round-tripping through the context
window.

- Every nested call still passes through the permission layer and appears as its
  own tool call in the CLI and TUI. The TUI renders nested calls as an indented
  call tree under the parent `execute` card, and `execute` summarizes the
  script's first line. `bash` still asks.
- `execute` is read-only: the script has no filesystem, network, or clock access
  of its own. `Date` is removed and no Node.js or QuickJS `std`/`os` modules are
  loaded; its only effects are permission-checked tool calls.
- Budgets are controlled by `program_timeout_secs`, `program_max_tool_calls`,
  and `program_max_output_bytes`, plus a fixed 64 MiB QuickJS heap cap.
  Cancelling the turn stops the interpreter at its next step.
- Tool failures throw a JavaScript error; use `try`/`catch` in the script to
  continue past them. Helpers also accept one JSON object with named arguments
  (`read({ path: "notes.txt", limit: 40 })`).
- Direct mode remains the default. Code Mode changes what the model sees, not
  what it is allowed to do.
- The interpreter and host bridge live in the standalone `hilo-program` crate;
  `hilo-core` adapts configuration, provider definitions, and permissions.

---

## Architecture

Hilo is a modular monolith. Both terminal clients drive the same application
runtime, agent loop, and tool registry.

```text
CLI (src/cli.rs)                 TUI (crates/tui)
      │                               │
      └──────────────┬────────────────┘
                     ▼
        App / session runtime (crates/core/src/app.rs)
                     │
        ┌────────────┼─────────────┐
        ▼            ▼             ▼
   Agent core   Session store   Auth manager
        │
        ├── Context builder (system prompt + project instructions + history)
        ├── Provider adapter (streaming, tool calls, model listing)
        └── Tool registry
                 │
                 ▼
            Permission layer
                 │
                 ▼
              Tool execution
```

Key boundaries:

- The agent core never renders to the terminal; it talks to the `AgentUi`
  trait.
- CLI and TUI are interchangeable clients. The TUI receives agent events over a
  channel and answers approvals through a `oneshot`.
- Provider adapters never orchestrate the loop. Credentials and OAuth refresh
  live in the auth module and are resolved per request.
- Tools never call the model.
- Every tool call passes through the permission layer before execution.
- Sessions are append-only; compaction appends a summary instead of rewriting
  history.
- Reasoning stays on a display-only channel and is never replayed as assistant
  content.

### Project layout

```text
hilo/
├── src/                     # binary facade: CLI entry point and telemetry
├── crates/
│   ├── core/                # presentation-independent runtime and agent core
│   │   └── src/
│   │       ├── agent/       # model/tool loop and AgentUi boundary
│   │       ├── auth/        # auth.json store, login/logout, OAuth flows
│   │       ├── config/      # configuration loading and validation
│   │       ├── context/     # request assembly
│   │       ├── permission/  # risk-based approval policy
│   │       ├── program.rs   # adapter to the Code Mode interpreter crate
│   │       ├── project/     # read-only project and Git snapshot
│   │       ├── provider/    # provider contract and protocol adapters
│   │       ├── resources/   # project instruction discovery
│   │       ├── session/     # session model and JSONL store
│   │       └── tools/       # tool trait, registry, built-ins
│   ├── program/             # standalone Code Mode interpreter (QuickJS)
│   └── tui/                 # Ratatui client
│       └── src/
│           ├── components/  # transcript, composer, header, modals
│           ├── widgets/     # Markdown, diffs, scrolling
│           ├── state.rs     # presentation state and key handling
│           └── app.rs       # terminal event loop
├── tests/                   # integration tests with a mock provider
├── eval/                    # real-model evaluation harness
├── examples/eval.rs
├── config.example.toml
└── docs/
    ├── adr/                 # architecture decision records
    ├── architecture/        # runtime and agent-loop design
    ├── guides/              # configuration, providers, tools
    └── development/         # contributor notes
```

For a component-by-component description, start with the
[architecture overview](./docs/architecture/overview.md). For a detailed
walkthrough of a turn, tool approvals, cancellation, limits, Code Mode, and
compaction, read the [agent loop guide](./docs/architecture/agent-loop.md).

---

## Development

```bash
cargo fmt
cargo check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Project rules:

- Keep the agent core independent of the CLI. Presentation features belong
  behind `AgentUi`, not inside the agent loop.
- Keep the TUI presentation-only. It must not change agent, provider, session,
  or tool behavior.
- Keep provider-specific logic inside the provider adapters.
- Return recoverable tool failures as `ToolOutcome::error` so the model can
  recover.
- Add a test for every new tool in `tests/tools.rs` and register it in
  `tools::default_registry()`.
- Never call live model endpoints in the default test suite.

The default tests use a mock provider, temporary directories, and local mock
HTTP servers for provider and auth behavior. See
[`docs/development/README.md`](./docs/development/README.md) for testing and
extension notes, and [`docs/adr/`](./docs/adr/README.md) for the design
decisions behind the current structure.

Logging uses `tracing`. Set `RUST_LOG` or pass `--verbose`:

```bash
RUST_LOG=hilo=debug hilo --print "hello"
```

API keys, authorization headers, and full source files are not logged by
default.

For a persistent, opt-in run trace (turn/provider/tool timings, first-token
latency, streaming progress, finish reasons, token usage including
reasoning-token counts, compaction attempts, and empty responses), enable
`--trace` or `[trace] enabled = true`. Entries are appended as JSON Lines with
redacted, character-capped previews (`preview_chars`, default 160, `0` for
metadata only). Events recorded inside a turn carry session/turn correlation
fields, and tool events carry the tool call id and call-tree parent/depth.
Inspect them with:

```bash
hilo --trace --print "hello"
hilo trace --last 50
hilo trace --follow                 # incremental real-time tail (100ms poll)
hilo trace --follow --session <id>  # filter by session id/prefix
hilo trace --follow --event tool    # exact event or event-name prefix
hilo trace --follow --level warn    # info, warn, or error
```

The TUI also has a live `/trace` overlay that subscribes to trace events in
memory without writing a trace file.

---

## Evaluation

The repository includes a small evaluation harness for real-model runs. It
measures task pass rate and cost so changes can be compared over time rather
than judged by impression.

```bash
cargo run --release --example eval -- --check          # validate the dataset
sh eval/selftest.sh                                    # validate the oracles
cargo run --release --example eval -- --mode both --trials 3
```

Each case runs in a fresh temporary repository and is graded on its end state
plus recorded tool calls, not on the model's prose. See
[`eval/README.md`](./eval/README.md) for case format, metrics, and comparison
workflow.

---

## Roadmap

Hilo is built in phases. The foundation, agent loop, tools, permissions,
sessions, TUI, and Code Mode are implemented. Planned work includes:

- Skills, prompt templates, and project-local extensions.
- Custom tool registration as an extension point.
- Further subagent orchestration controls.
- Additional polish for cancellation, approvals, and terminal rendering.

The [architecture decision records](./docs/adr/README.md) and the product
requirements document
([`hilo-product-requirements-v0.2-pi-inspired.md`](./hilo-product-requirements-v0.2-pi-inspired.md))
describe the longer-term design.

---

## Documentation

- [Architecture overview](./docs/architecture/overview.md)
- [Agent loop](./docs/architecture/agent-loop.md)
- [Configuration guide](./docs/guides/configuration.md)
- [Provider guide](./docs/guides/providers.md)
- [Tools and permissions](./docs/guides/tools-and-permissions.md)
- [Development notes](./docs/development/README.md)
- [Architecture decision records](./docs/adr/README.md)
- [Evaluation harness](./eval/README.md)
- [Example configuration](./config.example.toml)

---

## Contributing

Contributions are welcome. Before opening a pull request:

1. Open an issue for substantial changes so the design can be discussed first.
2. Keep changes focused and consistent with the module boundaries above.
3. Run `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`,
   and `cargo test --workspace`.
4. Add tests for behavior changes, especially tools, providers, permissions,
   and session handling.
5. Describe the user-visible behavior and any trade-offs in the pull request.

Please do not include credentials, private repository content, or generated
build artifacts in commits.

---

## Security

Hilo can read repository files, write files, and execute shell commands on your
machine. It is a coding assistant, not a sandbox.

- Review approval prompts, especially for `bash` and destructive commands.
- File tools are restricted to the repository root; shell commands are not.
- Provider credentials are stored locally in `auth.json` with mode `0600`.
- Avoid running Hilo with credentials or repository access you would not grant
  to a local process.

If you find a security issue, please report it privately to the maintainer
rather than opening a public issue with reproduction details.

---

## License

MIT. See [`LICENSE`](./LICENSE) and the `license` field in
[`Cargo.toml`](./Cargo.toml).

Hilo is inspired by Pi. It is an independent project and is not affiliated with
or endorsed by the Pi project.
