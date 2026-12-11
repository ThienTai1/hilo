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
- ✅ Full-screen **Ratatui TUI** (`--tui`) with streaming transcript and approval modal
- ✅ Provider trait with **Ollama** and **OpenAI-compatible** adapters (streaming)
- ✅ **Thinking/reasoning mode**: provider reasoning stream, Ollama `think`,
  prompt guidance, and a separate display channel
- ✅ Agent loop with tool calling, iteration/time limits, and structured results
- ✅ Built-in tools: `read`, `write`, `edit`, `ls`, `grep`, `find`, `bash`,
  `git_status`, `git_diff`
- ✅ Central risk-based permission policy with interactive approval
- ✅ Persistent local sessions (JSON metadata + append-only JSONL entries)
- ✅ Project instruction loading (`AGENTS.md`, `.hilo/AGENTS.md`)
- ✅ Unit + integration tests with a mocked provider (no live API required)

Not yet implemented (by design, see the roadmap): context compaction, session
branching/forking, skills, executable extensions, sandboxing, subagents.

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
and `/exit`.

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
| `--list-sessions` | List sessions for this project, then exit |
| `-v, --verbose` | Enable debug logging |

Non-interactive runs cannot answer approval prompts, so risky operations are
denied automatically and reported to the model.

### TUI keys

| Key | Action |
|-----|--------|
| `Enter` | Send the message |
| `PageUp` / `PageDown` | Scroll the transcript |
| `Esc` | Clear the input |
| `y` / `Enter` / `n` / `Esc` | Approve / deny an approval modal |
| `Ctrl+C` | Quit |

The TUI is a client of the same runtime as the CLI: streaming text, tool
activity, approvals, and session persistence behave identically.

### Thinking / reasoning

Thinking mode has three cooperating parts:

1. **Provider stream** — adapters emit `StreamEvent::Reasoning` for Ollama
   `message.thinking` and OpenAI-compatible `reasoning_content`.
2. **Request opt-in** — `thinking = true` sends Ollama's `think: true`; some
   OpenAI-compatible servers decide this server-side.
3. **Prompt guidance** — the system prompt asks the model to reason step by step
   and keep private chain-of-thought out of the final answer.

The CLI prints reasoning dimmed, and the TUI renders it with a `think:` label
in dim italic. It is persisted as a `reasoning` session entry for replay but is
excluded from the model context, so thoughts never masquerade as answers.

---

## Tools

| Tool | Purpose | Default risk |
|------|---------|--------------|
| `read` | Read a file or bounded line range | read-only |
| `write` | Create/overwrite a file in the repo | repository write |
| `edit` | Replace an exact string in a file | repository write |
| `ls` | List a directory | read-only |
| `grep` | Regex search across files | read-only |
| `find` | Find files by glob | read-only |
| `bash` | Run a shell command | shell (asks) / destructive (asks) |
| `git_status` | Inspect working tree status | read-only |
| `git_diff` | Inspect current changes | read-only |

File tools enforce repository scope (including symlink checks). `bash` runs with
your OS permissions and is **not** sandboxed.

Approval policy lives in one place (`src/permission/`):

- Reads, searches, Git inspection, and repo-scoped writes: allowed
- `bash`: asks, unless `permissions.auto_approve_shell = true`
- Destructive shell patterns: asks separately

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
Provider adapters (src/provider: ollama, openai)
      │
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
- Provider adapters never orchestrate the loop.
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
│   ├── context/           # request assembly
│   ├── provider/          # provider trait + Ollama/OpenAI adapters
│   ├── tools/             # tool trait, registry, built-ins
│   ├── permission/        # risk-based approval policy
│   ├── session/           # session model + JSONL store
│   ├── resources/         # project instructions discovery
│   └── tui/               # Ratatui client (state, channel UI, render)
├── tests/                 # integration tests (mock provider, temp dirs)
└── docs/
    ├── architecture/overview.md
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
pass `--verbose`. Secrets are never logged.

Live API calls are not part of the default test suite. Provider streaming and
tool behaviour are covered with unit tests and a mocked provider.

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
design and boundary rules.

## License

MIT
