# AGENTS.md

Instructions for AI coding agents working in this repository.

## What this project is

Hilo is a personal, Pi-inspired AI coding agent written in Rust. It is a modular
monolith with a plain agent loop and no agent framework. The design source of
truth is `hilo-product-requirements-v0.2-pi-inspired.md`.

## Ground rules

- Rust only. Do not introduce an agent framework or a TypeScript/runtime bridge.
- Keep the agent core independent from the CLI. New presentation features belong
  behind the `AgentUi` trait, not inside `crates/core/src/agent/`.
- TUI code (`crates/tui/`) is presentation only. It must not change agent,
  provider, session, or tool behaviour; extend `AgentUi` instead.
- Keep provider-specific logic inside `crates/core/src/provider/`. The agent
  loop must not branch on provider kind.
- Every tool call must go through `crates/core/src/permission/` before execution.
- Code Mode scripts (`crates/program/`) must never receive filesystem, network,
  or clock access directly. Every effect is a permission-checked tool call.
- `hilo-program` owns only the interpreter and host-call bridge and must not
  depend on `hilo-core`. Config, registry, risk, and permission adaptation stay
  in `crates/core/src/program.rs`.
- File tools must stay inside the repository root, including symlink checks.
- Sessions are append-only. Do not destructively rewrite history to shorten
  context; compaction (when added) should append a summary entry.
- Model reasoning is presentation-only. Keep it on its own stream/session
  channel; never replay it as assistant content in the model context.
- Never log API keys, authorization headers, or full source files by default.
- Prefer small, focused changes that match the existing module style.

## Conventions

- Errors: return `crate::error::HiloError` via `crate::Result<T>`.
- Tool failures are data: return `ToolOutcome::error(..)` so the model can
  recover, unless the failure is fatal to the run.
- New tools: implement `tools::Tool`, register it in `tools::default_registry()`,
  and add a test in `tests/tools.rs`.
- New providers: implement `provider::Provider` and add an adapter constructor
  used by `provider::build_provider`.
- Async code uses Tokio. Bound external work with timeouts.
- Tests must not call live model endpoints. Use the mock provider pattern in
  `tests/agent_loop.rs` and temporary directories for tool tests.

## Commands

```bash
cargo fmt
cargo check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Layout

- `crates/core/src/agent/` — loop and UI boundary
- `crates/core/src/provider/` — request/streaming contract + adapters
- `crates/core/src/tools/` — tool trait, registry, built-ins
- `crates/core/src/program.rs` — adapter to the Code Mode interpreter crate
- `crates/program/src/` — standalone QuickJS Code Mode interpreter and host bridge
- `crates/core/src/permission/` — central approval policy
- `crates/core/src/session/` — session model and JSONL persistence
- `crates/core/src/context/` — request assembly
- `crates/core/src/resources/` — project instruction discovery
- `crates/core/src/app.rs` — dependency wiring
- `src/cli.rs` — line-based terminal client
- `crates/tui/src/` — Ratatui client (state, channel UI, render)
- `docs/` — architecture, guides, development notes
