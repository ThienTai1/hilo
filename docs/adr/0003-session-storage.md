# ADR 0003: Append-only JSONL sessions with metadata sidecar

## Status
Accepted

## Context
Sessions must preserve enough history to reconstruct model conversations, survive
normal shutdown, support continuation, and anticipate branching and compaction.
A shortened context must never destroy original history.

## Decision
Store each session as:

- `<id>.json` — mutable metadata (project, endpoint, model, title, timestamps)
- `<id>.jsonl` — append-only entries (`user`, `assistant`, `tool_result`, `note`)

Entries carry `id`, `parent_id`, and `timestamp`. `parent_id` reserves the shape
for a future tree without rewriting the log. Compaction will append a summary
entry instead of deleting history.

## Alternatives
- SQLite: viable, but heavier for the first version and less directly inspectable.
- A single JSON document per session: rejected because every append rewrites the
  whole file and risks losing history.
- In-memory only: rejected; loses sessions on exit.

## Consequences
- Sessions are human-inspectable and crash-tolerant for appended entries.
- Metadata updates are cheap and separate from the entry log.
- Branching and compaction can be added later without a storage rewrite.
- Listing sessions reads metadata files; no index yet.
