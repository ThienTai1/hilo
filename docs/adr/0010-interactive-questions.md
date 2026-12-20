# ADR 0010: Structured interactive questions through the UI boundary

## Status

Accepted.

## Context

A model sometimes needs a user decision (for example which database, scope, or
follow-up detail) before acting. Guessing silently is worse, and reading input
from tool code would couple tools to a terminal and violate the permission and
presentation boundaries settled in ADRs 0004 and 0006.

## Decision

- Add a read-only built-in tool, `ask_user`, that accepts a bounded batch of
  questions (1–5) with 2–6 options each, optional `multi_select`, and optional
  custom/follow-up answers (`allow_custom`, default true).
- `Tool::question` is an optional capability that returns a validated
  `QuestionRequest` instead of executing. The agent handles it through
  `AgentUi::ask_user`, not inside the tool.
- The UI returns a structured `QuestionResponse` with selected option labels
  and optional custom text per question. The agent serializes it as the normal
  `ToolResult`, so it is persisted and replayed like any other tool result.
- Question prompts use the existing `approval_timeout_secs` budget and
  cooperative `Cancellation`. Dismissal or timeout produces a recoverable error
  tool result; turn cancellation still returns `HiloError::Cancelled` and
  records cancelled results.
- The TUI renders a modal with arrow/Enter selection, Space toggling for
  multi-select, and an `Other` custom input; `Ctrl+C` cancels the turn. The CLI
  prints numbered choices and reads selections/custom text from stdin.
  Non-interactive UIs inherit a default `None` response and therefore dismiss
  questions.
- Code Mode exposes the same tool as `ask_user({ questions: [...] })`; because
  it calls back through the agent's normal `execute_call` path, permissions,
  UI events, timeouts, and cancellation behave identically.

## Consequences

- Tools stay terminal-independent and the core stays presentation-free.
- Answers are append-only session history and survive export/fork/compaction
  like other tool results.
- Prompts block the turn until answered, dismissed, timed out, or cancelled;
  there is no background question queue or suggested-prompt UI.
- Question prompts share the approval timeout rather than adding another
  runtime setting.
