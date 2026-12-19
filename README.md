# Hilo 🦀

Hilo is a personal, **Pi-inspired AI coding agent** written in Rust. It runs in
the terminal, connects to OpenAI-compatible or Ollama-compatible endpoints, and
works through a small, understandable model/tool loop.

Hilo is intentionally **not** an agent framework. It is a modular monolith with
explicit interfaces for providers, tools, context, permissions, and sessions, so
the runtime stays readable and debuggable.

> Design source of truth: [`hilo-product-requirements-v0.2-pi-inspired.md`](./hilo-product-requirements-v0.2-pi-inspired.md)

---

## Status

The project was rebuilt from the v0.2 PRD. The foundation and a working
single-agent tool loop are in place:

- ✅ CLI chat loop with streamed output, tool activity, and approvals
- ✅ Full-screen **Ratatui TUI** (`--tui`) with streaming transcript, Markdown,
  multiline input, activity panel, approval modal, project/status bars, slash
  commands (`/model`, `/settings`, `/sessions`, …), and editable settings that
  persist to TOML; the last-used endpoint/model is remembered across launches
- ✅ Provider trait with **Ollama**, **OpenAI-compatible**, **OpenRouter**,
  **Anthropic**, **Google Gemini**, **OpenAI Codex**, and **GitHub Copilot**
  adapters (streaming, tool calls, model listing)
- ✅ Pi-style provider authentication: `auth login` / `auth logout` / `auth status`
  for API-key and subscription OAuth providers (Claude Pro/Max, ChatGPT Plus/Pro,
  Google AI Ultra, GitHub Copilot, OpenRouter), credentials stored in
  `~/.config/hilo/auth.json` (mode `0600`)
- ✅ **Thinking/reasoning mode**: provider reasoning stream, Ollama `think`,
  prompt guidance, and a separate display channel
- ✅ Agent loop with tool calling, iteration/time limits, and structured results
- ✅ Built-in tools: `read`, `write`, `edit`, `bash`, `web_search`, `web_fetch`
- ✅ Central risk-based permission policy with interactive approval
- ✅ **Code Mode** (`--code-mode` or `runtime.tool_mode = "code"`): one
  `execute` tool runs a Rhai script that calls the other tools as functions, so
  loops and filtering stay out of the model context
- ✅ Persistent local sessions (JSON metadata + append-only JSONL entries) with
  rename, restore/picker, JSON import/export, and fork; `/compact` appends a
  summary note so older history is no longer replayed to the model
- ✅ Project instruction loading (`AGENTS.md`, `.hilo/AGENTS.md`)
- ✅ Unit + integration tests with a mocked provider (no live API required)

Not yet implemented (by design, see the roadmap): automatic context
compaction, skills, executable extensions, sandboxing, subagents.

---

## Quick start

### 1. Build

```bash
cargo build
cargo test
```

### 2. Configure a provider

Create a config at the platform config path (or pass `--config`):

- Linux: `~/.config/hilo/config.toml`
- macOS: `~/Library/Application Support/hilo/config.toml`

See [`config.example.toml`](./config.example.toml) for a full example. Minimal
Ollama setup:

```toml
default_endpoint = "ollama"

[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
```

If you prefer environment variables, copy [`.env.example`](./.env.example) to
`.env`; Hilo will add an Ollama endpoint automatically when none is configured.

For hosted providers, log in once instead of putting keys in config:

```bash
hilo auth login anthropic          # Claude Pro/Max or an Anthropic API key
hilo auth login openai-codex       # ChatGPT Plus/Pro
hilo auth login google             # Gemini API key or Google AI Ultra
hilo auth login github-copilot     # GitHub Copilot
hilo auth login openrouter         # API key or OpenRouter OAuth
hilo auth status                   # show sources and token expiry
```

See the [provider guide](./docs/guides/providers.md) for provider-specific
notes and [`config.example.toml`](./config.example.toml) for endpoint examples.

### 3. Enable thinking (optional)

Set `thinking = true` on an endpoint to turn on reasoning support:

```toml
[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "deepseek-r1:8b"
thinking = true
```

For Ollama this sends `think: true`; the model's `thinking` stream is shown
separately from the answer. For OpenAI-compatible servers, Hilo reads
`reasoning_content` when the server emits it (DeepSeek-style), and also adds
step-by-step guidance to the system prompt. Reasoning is stored as display-only
history and is never replayed to the model as an assistant answer.

### 4. Run

```bash
# Interactive session in the current repository (line-based CLI)
cargo run

# Full-screen Ratatui interface
cargo run -- --tui

# Choose a project and endpoint
cargo run -- --project ~/code/my-app --endpoint openai

# Continue the most recent session for the project
cargo run -- --continue

# One-shot, non-interactive prompt
cargo run -- --print "Explain the module layout in src/"
```

Inside the interactive session, use `/help`, `/session`, `/sessions`, `/new`,
`/resume <id>`, `/rename [title]`, `/export [path]`, `/import <path>`,
`/fork [title]`, `/compact [instructions]`, `/login [provider]`,
`/logout [provider]`, and `/quit` (or `/exit`).

---

## CLI

| Flag | Description |
|------|-------------|
| `-C, --project <DIR>` | Repository to operate in (defaults to cwd) |
| `--config <FILE>` | Path to a `config.toml` |
| `-e, --endpoint <NAME>` | Configured endpoint for a new session |
| `--session <ID>` | Resume a specific session |
| `--continue` | Continue the latest session for this project |
| `-p, --print <PROMPT>` | Run one prompt non-interactively, then exit |
| `-t, --tui` | Launch the full-screen Ratatui interface |
| `--code-mode` | Advertise one `execute` tool that runs scripts (see below) |
| `--list-sessions` | List sessions for this project, then exit |
| `-v, --verbose` | Enable debug logging |

Non-interactive runs cannot answer approval prompts, so risky operations are
denied automatically and reported to the model.

### Provider authentication

Hilo stores credentials in a Pi-compatible `auth.json` at
`~/.config/hilo/auth.json` (override with `HILO_AUTH_FILE`). The file is written
atomically with mode `0600` on Unix. No OS keychain is used.

| Command | Action |
|---------|--------|
| `hilo auth login [provider]` | Interactive login picker, or log in to a specific provider |
| `hilo auth login <provider> --api-key` | Force API-key login where both methods exist |
| `hilo auth login <provider> --no-browser` | Do not try to open a browser |
| `hilo auth logout [provider]` | Remove the stored credential |
| `hilo auth status [provider]` | Show credential source, account, and expiry |

Provider IDs and aliases: `anthropic` (`claude`), `openai`, `openai-codex`
(`codex`, `chatgpt`), `google` (`gemini`), `github-copilot` (`copilot`), and
`openrouter`. Login methods:

- **API keys**: Anthropic, OpenAI, Google Gemini, GitHub Copilot, OpenRouter.
- **Subscription OAuth**: Claude Pro/Max, ChatGPT Plus/Pro, Google AI Ultra,
  GitHub Copilot, and OpenRouter.
- OAuth tokens refresh automatically under a shared lock when they are within
  five minutes of expiry.
- Environment variables still take precedence: an endpoint's explicit
  `api_key_env`, then the provider's conventional variable (`ANTHROPIC_API_KEY`,
  `OPENAI_API_KEY`, `GEMINI_API_KEY`, `COPILOT_GITHUB_TOKEN`,
  `OPENROUTER_API_KEY`), then the stored credential.
- Google AI Ultra login requires a Desktop OAuth client supplied through
  `HILO_GOOGLE_CLIENT_ID` and `HILO_GOOGLE_CLIENT_SECRET` (or `GOOGLE_*`).

### Sessions

Sessions are stored per project as `<id>.json` metadata plus an append-only
`<id>.jsonl` entry log. Prompts, assistant replies, tool calls/results, and
reasoning entries are written as the turn runs.

```bash
hilo --list-sessions                     # or: hilo session list
hilo --session <ID>                      # resume by id or unique id prefix
hilo --continue                          # continue the latest session for the project
hilo session rename <ID> "Fix login"     # set the title (omit the title to clear it)
hilo session export <ID> [path]          # write a portable JSON archive
hilo session import <archive.json>       # copy an archive in as a new session
hilo session delete <ID>                 # delete a session and its history
hilo session fork <ID> [title]           # copy history into a new session
hilo session fork <ID> --at <N> [title]  # fork through message N (1-based)
```

Exports are JSON archives (`version = 1`) containing metadata and all entries.
Imports always create a fresh session id bound to the current project, so they
never overwrite an existing session. In the interactive CLI, `/resume` without
an id lists sessions; `/resume <id>` restores one; `/rename`, `/export`,
`/import`, `/fork`, and `/fork --at <n>` are available too.

New sessions reuse the endpoint and model last selected in a session (saved in
a sibling `.state.json` next to the config file), rather than resetting to the
configured default on every launch. Configuration changes saved from the TUI
settings screen persist to the config file and are loaded on restart.

### TUI keys

| Key | Action |
|-----|--------|
| `Enter` | Send the message |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Insert a newline |
| `Up` / `Down` | Move between lines, then browse input history |
| `PageUp` / `PageDown` | Scroll the transcript |
| `Esc` | Cancel the edit, or interrupt the running turn |
| `Ctrl+C` | Interrupt the running turn; quit when idle |
| `Ctrl+L` | Refresh the screen |
| `Ctrl+T` | Toggle the separate reasoning view |
| `Ctrl+D` | Quit when the input is empty; otherwise delete forward |
| `y` / `Enter` | Allow an approval |
| `a` | Always allow this tool and risk for the session |
| `n` / `Esc` | Reject an approval |
| `q` | Shortcut for `/quit` |

### TUI slash commands

Commands are handled by the TUI and never sent to the model.

| Command | Action |
|---------|--------|
| `/help` | Open the grouped command reference (`↑`/`↓` scroll, `Esc` close) |
| `/model` | Open a picker of models available to the active endpoint |
| `/model <name>` | Switch this session to another configured endpoint |
| `/login [provider]` | Log in to a provider through an interactive prompt |
| `/logout [provider]` | Remove a stored provider credential |
| `/settings` | Open the editable settings screen |
| `/new` | Start a new session |
| `/sessions` | Open the saved-session picker |
| `/resume [id]` | Restore a session by id/prefix, or open the picker |
| `/rename [title]` | Open the title dialog (or set it directly when a title is provided) |
| `/export [path]` | Export the current session as a JSON archive |
| `/import <path>` | Import an archive as a new session |
| `/fork` | Open the message picker and fork through the selected message |
| `/fork <title>` | Fork at the latest message with an explicit title |
| `/fork --at <n> [title]` | Fork through message `n` (1-based) |
| `/clear` | Clear the transcript and activity panel (history on disk is kept) |
| `/reasoning` | Toggle the reasoning view (same as `Ctrl+T`) |
| `/quit` | Exit Hilo |

`/fork` opens a scrollable picker of the session's persisted entries (user,
assistant, tool results, reasoning) with the latest preselected. `Enter` forks
through the selected message; if it is an assistant tool-call message, its
matching tool results are included so the new history stays valid.

Typing `/` opens an inline palette that filters command names; `/model ` filters
endpoint names and `/login `/`/logout ` filter provider IDs. Use `Up`/`Down` to
choose, `Tab` to complete, `Enter` to complete a partial command (or run an
exact one), and `Esc` to dismiss. `/model` lists the active endpoint's models
from the provider (Ollama tags, `/models` catalogs, or the Copilot catalog;
Codex reports its configured model); selecting one updates only the current
session. After TUI login, the model list for a matching active endpoint is
refreshed automatically.

`/settings` is a grouped, scrollable editor for display preferences (theme,
startup reasoning view, header context usage, auto-scroll), tool mode (`direct`
or `code`), runtime and code-mode limits, permission flags, and the active
endpoint's `thinking` flag. `Up`/`Down` selects, `Enter` toggles a boolean,
cycles a choice, or edits a number, `Left`/`Right` cycle a choice, `s` (or
`Ctrl+S`) saves, and `Esc` discards unsaved edits and closes. Saving validates first, writes the TOML config
atomically to the file shown in the pane, and applies the new values to
subsequent turns. `/model` changes only the current session's endpoint/model and
remembers that choice for new sessions on the next launch; the config file's
`default_endpoint` is left unchanged.

`/sessions` (or `/resume` with no id) opens a picker listing saved sessions for
this project with their title, short id, endpoint, and model. `Up`/`Down`
selects, `Enter` restores the session and its transcript, and `Esc` closes.
Press `d` or `Delete` in the picker to delete the selected session; press `y`
to confirm. The active session cannot be deleted until you switch away. The
header shows the session title (or short id) beside the project path.

The TUI is a client of the same runtime as the CLI: streaming text, tool
activity, approvals, and session persistence behave identically. Tool calls are
tracked as Pending, Running, Completed, Failed, or Cancelled activities. The
header shows the project and Git branch on the left, and the active
`endpoint / model` with context-window usage on the right (`(6.4%)8.2k/128k`).
Usage turns yellow at 70% and red at 90%. For Ollama, Hilo reads the model's
native maximum from `/api/show` automatically, so the header can show
`(0.0%)0/131k` before the first request and `(6.4%)8.2k/131k` once tokens are reported.
Other providers can set `context_window` on the endpoint (for example
`131072`); without either source Hilo shows the last request's input tokens
(`8.2k tok`). The footer shows
status plus live runtime while a turn is running, and the CLI prints tool count,
in/out tokens, and elapsed time after each turn.

### Thinking / reasoning

Thinking mode has three cooperating parts:

1. **Provider stream** — adapters emit `StreamEvent::Reasoning` for Ollama
   `message.thinking` and OpenAI-compatible `reasoning_content`.
2. **Request opt-in** — `thinking = true` sends Ollama's `think: true`; some
   OpenAI-compatible servers decide this server-side.
3. **Prompt guidance** — the system prompt asks the model to reason step by step
   and keep private chain-of-thought out of the final answer.

The CLI prints reasoning dimmed. The TUI keeps reasoning hidden behind a
separate view toggled with `Ctrl+T`, so private chain-of-thought never appears as
ordinary assistant text. The TUI status bar shows `think:on` when the active
endpoint has thinking enabled and `think:off` otherwise, plus `reason:on/off`
for the reasoning view. Reasoning is persisted as a `reasoning` session entry
for replay but is excluded from the model context, so thoughts never masquerade
as answers.

---

## Tools

| Tool | Purpose | Default risk |
|------|---------|--------------|
| `read` | Read a file or bounded line range | read-only |
| `write` | Create/overwrite a file in the repo | repository write |
| `edit` | Replace an exact string in a file | repository write |
| `bash` | Run a shell command | shell (asks) / destructive (asks) |
| `web_search` | Search the public web (DuckDuckGo HTML results) | read-only |
| `web_fetch` | Fetch an HTTP(S) URL; HTML becomes Markdown by default | read-only |

File tools enforce repository scope (including symlink checks). Web tools only
allow `http`/`https` URLs (no embedded credentials), cap the raw response before
conversion, and truncate the returned output. `bash` runs with your OS
permissions and is **not** sandboxed.

Approval policy lives in one place (`src/permission/`):

- Repository reads/writes and web reads: allowed
- `bash`: asks, unless `permissions.auto_approve_shell = true`
- Destructive shell patterns: asks separately

## Code Mode

`--code-mode` (or `runtime.tool_mode = "code"`) replaces the tool list with a
single `execute` tool. The model writes a short [Rhai](https://rhai.rs) script
and calls the tools as functions:

```rhai
// Search the web and inspect the returned lines.
let results = web_search("rust async book");
let lines = results.split("\n");
print(`${lines.len()} result lines`);
lines
```

The script loops, filters, and joins inside the interpreter, so intermediate
tool output never enters the model context. Only what it prints and returns
comes back.

- Every nested call goes through the same permission layer and appears as its
  own tool call in the CLI and TUI. `bash` still asks.
- `execute` itself is read-only: the script has no filesystem, network, or
  clock of its own, so its only effects are the calls it makes.
- Budgets come from `program_timeout_secs` (wall clock, excluding time inside
  tool calls), `program_max_tool_calls`, and `program_max_output_bytes`.
  Cancelling the turn stops the interpreter at its next step.
- Tool failures throw. Use `try`/`catch` in the script to continue past them.
- Direct mode stays the default: Code Mode changes what the model sees, not
  what it is allowed to do.

---

## Architecture

```text
CLI (src/cli.rs)          TUI (src/tui)
      │                       │
      └───────────┬───────────┘
                  ▼
Application / Session runtime (src/app.rs)
      │
      ├──────────────┐
      ▼              ▼
Agent Core        Session Manager
(src/agent)       (src/session)
      │
      ├── Context builder (src/context)
      ▼
Provider adapters (src/provider: ollama, openai, openrouter, anthropic,
                  google, openai_codex, github_copilot)
      │  auth resolution + OAuth refresh (src/auth)
      ▼
Model endpoint

Agent Core
      │
      ▼
Tool registry (src/tools)
      │
      ▼
Permission layer (src/permission)
```

Key boundaries:

- `agent` never renders to the terminal; it talks to an `AgentUi` trait.
- CLI and TUI are interchangeable clients; the TUI receives agent events over a
  channel and answers approvals with a oneshot.
- Provider adapters never orchestrate the loop; credentials and OAuth refresh
  live in `src/auth/` and are resolved per request.
- Tools never call the model.
- Every tool call passes through the permission layer before execution.
- Sessions are append-only JSONL so history is never destructively rewritten.

### Project layout

```text
hilo/
├── Cargo.toml
├── config.example.toml
├── AGENTS.md
├── src/
│   ├── main.rs            # entry point
│   ├── lib.rs             # crate surface
│   ├── cli.rs             # line-based terminal client
│   ├── app.rs             # application/session runtime wiring
│   ├── config.rs          # configuration loading/validation
│   ├── error.rs           # shared error type
│   ├── telemetry.rs       # structured logging init
│   ├── agent/             # model/tool loop + UI boundary
│   ├── auth/              # auth.json store, login/logout, OAuth refresh flows
│   ├── context/           # request assembly
│   ├── provider/          # provider trait + protocol adapters
│   ├── tools/             # tool trait, registry, built-ins
│   ├── permission/        # risk-based approval policy
│   ├── project/           # read-only project + Git snapshot
│   ├── session/           # session model + JSONL store
│   ├── resources/         # project instructions discovery
│   └── tui/               # Ratatui client (state, commands, Markdown, render)
├── tests/                 # integration tests (mock provider, temp dirs)
└── docs/
    ├── architecture/overview.md
    ├── architecture/agent-loop.md
    ├── guides/configuration.md
    ├── guides/providers.md
    ├── guides/tools-and-permissions.md
    └── development/README.md
```

---

## Development

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

Logging uses `tracing`; set `RUST_LOG` (for example `RUST_LOG=hilo=debug`) or
pass `--verbose`. Secrets are never logged. Credentials belong in
`auth.json` (or environment variables), not in `config.toml`.

Live API calls are not part of the default test suite. Provider streaming and
tool behaviour are covered with unit tests and a mocked provider.

To measure a real model, use the evaluation dataset in [`eval/`](./eval/README.md).
It runs the same tasks in direct mode and Code Mode so a change can be judged by
pass rate and cost instead of by impression:

```bash
cargo run --release --example eval -- --check   # validate the dataset
sh eval/selftest.sh                             # validate its oracles
cargo run --release --example eval -- --mode both --trials 3
```

---

## Roadmap

Following the PRD phases:

1. **Foundation** — done
2. **Minimal agent loop** — done
3. **Tool calling** — done (built-ins + permissions)
4. **Persistent sessions and project context** — core done; branching later
5. **Extensibility** — skills, prompt templates, custom tool registration
6. **Polish** — compaction, cancellation UX, richer TUI, optional sandbox

See [`docs/architecture/overview.md`](./docs/architecture/overview.md) for the
design and boundary rules, and
[`docs/architecture/agent-loop.md`](./docs/architecture/agent-loop.md) for how
a turn, its model requests, tool calls, cancellation, and compaction actually
run.

## License

MIT
