# ADR 0007: Reasoning as a separate provider stream and session entry

## Status
Accepted

## Context
Reasoning-capable models expose private thinking alongside the answer: Ollama
returns `message.thinking`, and OpenAI-compatible servers (for example
DeepSeek) return `reasoning_content`. Some models also need an explicit request
flag (Ollama's `think`) or prompt guidance. Mixing this text into assistant
content would pollute the conversation and risk feeding private thoughts back to
the model as committed answers.

## Decision
Add a first-class reasoning channel:

- `StreamEvent::Reasoning(String)` and `ChatResponse.reasoning`.
- Ollama sends `think: true` when the endpoint has `thinking = true`, and reads
  `thinking` / `reasoning_content` / `reasoning`.
- The OpenAI adapter reads `reasoning_content` (plus compatible variants) from
  both streamed deltas and complete responses.
- `AgentUi::on_reasoning` is a presentation callback; the agent accumulates
  reasoning separately from `content`.
- Sessions persist reasoning as `EntryKind::Reasoning`, a display-only entry
  that the context builder deliberately skips.
- The endpoint's `thinking` flag also enables prompt-level step-by-step
  guidance in the context builder.

## Alternatives
- Append reasoning to the assistant content: rejected; breaks tool-call
  semantics and pollutes the model context.
- Persist reasoning as a `Note`: rejected because it removes the UI distinction
  between machine reasoning and user/system notes.
- Send provider-specific reasoning request fields everywhere: rejected; unknown
  fields can cause some OpenAI-compatible servers to error.

## Consequences
- Reasoning can be displayed, replayed after resume, and audited without being
  re-sent to the model.
- Provider adapters remain the only place that knows reasoning wire formats.
- `thinking` is opt-in per endpoint because not every model supports it.
