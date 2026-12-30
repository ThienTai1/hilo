# Architecture Decision Records

Short records of significant decisions. Each ADR captures context, decision,
alternatives, consequences, and status.

| ADR | Title | Status |
|-----|-------|--------|
| [0001](./0001-rust-modular-monolith.md) | Rust modular monolith, no agent framework | Accepted |
| [0002](./0002-provider-interface.md) | Provider-independent interface with Ollama/OpenAI adapters | Accepted |
| [0003](./0003-session-storage.md) | Append-only JSONL sessions with metadata sidecar | Accepted |
| [0004](./0004-risk-based-permissions.md) | Central risk-based permission layer | Accepted |
| [0005](./0005-context-assembly.md) | Separate context builder from the agent loop | Accepted |
| [0006](./0006-ratatui-tui-client.md) | Ratatui TUI as a channel-driven client | Accepted |
| [0007](./0007-reasoning-channel.md) | Reasoning as a separate provider stream and session entry | Accepted |
| [0008](./0008-code-mode.md) | Code Mode: one scripted tool instead of a tool list | Accepted |
| [0009](./0009-provider-auth.md) | Pi-style provider authentication and subscription adapters | Accepted |
| [0010](./0010-interactive-questions.md) | Structured interactive questions through the UI boundary | Accepted |
| [0011](./0011-remote-ollama-endpoints.md) | Remote Ollama endpoints on other devices over configured URLs | Accepted |
| [0012](./0012-gpui-desktop-client.md) | GPUI desktop client grouped into feature crates under `crates/gui` | Accepted |

Candidate future ADRs: compaction strategy, skills/extensions, sandbox.
