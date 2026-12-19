# Development

## Setup

```bash
git clone <repo>
cd hilo
cargo build
cargo test
```

Rust edition 2024, stable toolchain.

## Commands

```bash
cargo fmt
cargo check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Testing approach

- **Unit tests** beside modules: config parsing, context assembly, permission
  decisions, session round-trips, provider parsing helpers.
- **Agent loop tests** (`tests/agent_loop.rs`) use a mocked `Provider` and a
  `TestUi`; they verify persistence order, tool execution, approvals, and
  iteration limits without network access.
- **Tool tests** (`tests/tools.rs`) use `tempfile` directories and verify scope
  rejection and output behaviour.
- **Provider and auth tests** use local mock HTTP servers and temporary
  `auth.json` files (via `HILO_AUTH_FILE` or `AuthStore::new`) for streaming,
  model listing, token refresh, DPoP nonce retries, and login/logout state.

Rules:

- Never call live model endpoints in the default suite.
- Prefer temporary directories over shared paths.
- A tool failure should be returned as `ToolOutcome::error`, not panic.

## TUI testing

The Ratatui client needs a real terminal, so it is not part of the automated
suite. State transitions (input editing, transcript flushing, tool status,
scrolling) are unit-tested in `src/tui/state.rs`.

Manual smoke test:

```bash
cargo run -- --tui
```

Verify streaming text, reasoning display when the endpoint supports it, tool
activity, the approval modal (`y`/`n`), `/model` loading and selection,
`/login` prompt handling and post-login model refresh, scrolling, `Esc`, and
that `Ctrl+C` restores the terminal. `ratatui::init` installs a panic hook that
restores the terminal on panic. Auth prompts use the same modal plumbing as
approvals; tests should never open a real browser or call a live OAuth
endpoint.

## Logging

`tracing` is initialised in `src/telemetry.rs`. Use `--verbose` or `RUST_LOG`:

```bash
RUST_LOG=hilo=debug cargo run -- --print "hello"
```

Never log credentials, authorization headers, or full file contents by default.

## Adding a provider

1. Add a `ProviderKind` variant with its serde name/aliases, default base URL,
   and auth provider id in `src/config.rs`.
2. Implement `provider::Provider` (`chat`, `stream_chat`, and `list_models`
   when the provider exposes a catalog). Resolve auth per request through the
   shared `AuthManager` (`resolve`), not once at construction.
3. Parse the provider's streaming format into `StreamEvent`s, including any
   reasoning channel (`StreamEvent::Reasoning`).
4. Assemble fragmented tool calls before emitting `StreamEvent::ToolCall`.
5. Wire it into `provider::build_provider_with_auth` (and the env wrapper).
6. If the provider needs login/refresh, add it to `auth::PROVIDERS` and
   `auth::flows` (`login_provider`, `refresh_credential`). Keep prompts and
   progress behind `AuthInteraction`; expose no terminal or TUI types.
7. Add parsing and mock-server tests; never require network or live endpoints.

## Adding a tool

See [tools and permissions](../guides/tools-and-permissions.md#adding-a-tool).

## Debugging a session

Sessions are human-readable. List them from the CLI:

```bash
cargo run -- --list-sessions
```

Then open the session directory (platform data directory plus `hilo/sessions`,
or your `storage.sessions_dir` override). Session metadata is `<id>.json`; the
append-only log is `<id>.jsonl`. You can inspect entries with `jq` or a text
editor. Do not rewrite logs destructively.
