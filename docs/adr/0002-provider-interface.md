# ADR 0002: Provider-independent interface with Ollama/OpenAI adapters

## Status
Accepted

## Context
Endpoints differ in authentication, request shape, streaming format, and tool-call
encoding. The agent loop must not branch on provider kind, and the initial scope
requires both OpenAI-compatible and Ollama-compatible endpoints.

## Decision
Define a `Provider` trait with `chat` and `stream_chat`. Normalise everything to
provider-independent `Message`, `ToolCall`, `ChatRequest`, `ChatResponse`, and
`StreamEvent` types. Adapters own protocol details and assemble fragmented tool
calls before emitting them. The agent consumes only stream events.

## Alternatives
- Let the agent call HTTP directly: rejected; couples orchestration to protocol.
- A single generic "OpenAI-compatible" adapter for everything: rejected because
  Ollama's native chat/tool formats differ meaningfully.
- A complex routing layer: deferred; manual endpoint selection is enough for MVP.

## Consequences
- Adding a provider means one trait implementation plus registration.
- Streaming/tool-call parsing is tested per adapter, without live calls.
- Some provider capabilities may be approximated; capability flags can evolve.
