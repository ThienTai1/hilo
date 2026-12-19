# Session Fork — Design Plan

**Goal**: Let a user branch a saved conversation with `/fork`: Hilo copies the
current session's completed history into a new independent session, leaving the
original append-only history untouched.

---

## Scope (MVP)

- Fork **at the current tip** of a session (all persisted entries).
- Fork **through a specific message** (inclusive prefix); assistant tool-call
  messages automatically include their trailing matching tool results so a
  call/result pair is never split.
- Fork from the active session in the TUI/interactive CLI.
- Fork any saved session for the current project from the CLI.
- Switch the TUI / interactive CLI to the new fork so continuation is obvious.
- Preserve provenance with `parent_session_id`.

Deliberately deferred:

- Forking from the TUI session picker with a dedicated key.
- Forking from a mid-message token position rather than a message boundary.
- Copying session-scoped permission grants, draft input, or transient header
  state (tokens/context window); the fork starts with fresh runtime state.

---

## Model & Storage

### Session metadata

Add optional, backward-compatible metadata:

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub parent_session_id: Option<String>,
```

Existing `<id>.json` files load with `None`. Exports include the field only
when set; imports clear it because the parent may not exist in the target store.

### `SessionStore::fork` / `fork_at`

- Load/copy the source session in memory.
- Generate a fresh session id.
- Keep project, endpoint, model, entries, and entry `parent_id` links intact
  (tool-call/result links use entry ids).
- `fork_at(source, index, title)` copies the inclusive prefix through
  `index` and extends through contiguous trailing tool results until every
  assistant tool call in the prefix has its matching result.
- Set `parent_session_id = Some(source.id)`.
- Title: explicit non-empty title if given; otherwise
  `"<source display name> (fork)"`.
- Reset `created_at`/`updated_at` to now.
- Write a new `<id>.json` + `<id>.jsonl`; never touch source files.

### `App::fork_session` / `fork_session_at`

- Verify the source session belongs to the current project.
- Delegate to the matching `SessionStore` method.
- Reject work while a turn is running at the client layer.

---

## Clients

- **CLI:** `hilo session fork <id> [title]` and
  `hilo session fork <id> --at <message-number> [title]`.
- **Interactive CLI:** `/fork [title]` forks at the tip and
  `/fork --at <n> [title]` forks through message `n`; the active session
  switches to the fork and `/help` lists both.
- **TUI:** `/fork` opens a scrollable message picker (latest preselected) and
  Enter forks through the chosen entry; `/fork <title>` forks at the tip with a
  title; `/fork --at <n> [title]` targets directly. State is rebuilt from the
  new session and the footer reports the fork and parent.

---

## Tests

- Store/App: fork creates a distinct id, copies entries, keeps source unchanged,
  records `parent_session_id`.
- Store/App: `fork_at` copies only the prefix and completes tool-call pairs.
- Fork appends do not mutate the source log.
- Import/export: archive round-trips; import clears `parent_session_id`.
- App rejects forking a session from another project.
- TUI: picker selection returns the chosen entry index; `/fork --at` parses;
  running-turn guard.
- CLI help/docs updated.

---

## Edge Cases

- Source untitled → title becomes `"<short-id> (fork)"`.
- Explicit title whitespace-normalized by existing `set_title`.
- Empty source history still creates an empty fork.
- Active session deletion remains unrelated: a fork is just a normal session
  and can be deleted like any other.
