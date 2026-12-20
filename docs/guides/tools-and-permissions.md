# Tools and permissions

## Tool contract

Every tool implements `tools::Tool`:

- stable `name`
- model-facing `description`
- JSON `parameters` schema
- optional risk classification from arguments
- async `execute` returning a structured `ToolOutcome`

Tools receive a `ToolContext` with the repository root, timeouts, output caps,
and scope helpers. They never call the model and never render UI.

The registry only advertises enabled tools; the model sees their definitions in
each request.

## Built-in tools

| Tool | Arguments | Behaviour |
|------|-----------|-----------|
| `read` | `path`, `offset`, `limit` | Numbered lines, bounded range |
| `write` | `path`, `content` | Create/overwrite, creates parent dirs |
| `edit` | `path`, `old_string`, `new_string`, `replace_all` | Exact replacement; single match required by default |
| `bash` | `command`, `timeout_secs` | `sh -c`, captured output, exit status |
| `web_search` | `query`, `max_results` | DuckDuckGo HTML search; returns titles, URLs, and snippets (max 10) |
| `web_fetch` | `url`, `format`, `timeout_secs` | GET an HTTP(S) URL; HTML to `markdown` (default), `text`, or raw `html` |

File tools resolve paths lexically and then canonically, so `..` and symlinks
cannot escape the repository root. `allow_outside_repo` is reserved; the MVP file
tools intentionally do not follow paths outside the root.

Output is capped by `max_tool_output_bytes`; `read` is also capped by
`read_limit_lines`. Web tools reject non-`http`/`https` URLs and embedded URL
credentials, read at most a bounded raw response before conversion, and cap the
final output. `web_fetch` rejects non-textual content types such as images and
PDFs.

## Permissions

The permission layer is centralized in `src/permission/`. It classifies each call
as one of:

| Risk | Default decision |
|------|------------------|
| `ReadOnly` | Allow |
| `RepositoryWrite` | Allow |
| `Shell` | Ask |
| `Destructive` | Ask |

`ReadOnly` covers repository reads and public web search/fetch. `bash` is
`Shell`; commands matching destructive patterns (for example `rm -rf`, `sudo`,
`git reset --hard`, forced pushes) are `Destructive`.

Approval flow:

1. The agent resolves the tool and computes risk from the actual arguments.
2. The permission layer returns `Allow`, `Ask`, or `Deny`.
3. On `Ask`, the client shows the tool, risk, summary, arguments, and working
   directory. The CLI asks `y/N/a`; the TUI offers `y`/Enter (allow), `a`
   (always allow), and `n`/Esc (reject).
4. `AlwaysAllow` records a session-scoped grant in Agent Core for that tool and
   risk. A policy `Deny` still wins and grants are not persisted across restarts.
5. A denial is returned to the model as an error tool result, not a crash.
6. On timeout or cancellation, the approval prompt is closed and a structured
   result is still recorded.

In non-interactive mode (`--print`), approvals are denied automatically and the
model is told so.

## Shell safety

- `bash` runs with your OS user's permissions.
- Timeouts and output limits are enforced.
- The command is shown before execution.
- This is **not** a sandbox. A process can still read/write anything your user
  can. Sandboxing is a future, separate design decision.

## Adding a tool

1. Implement `Tool` in `src/tools/`.
2. Register it in `tools::default_registry()`.
3. Add schema, risk, and timeout handling.
4. Add a test in `tests/tools.rs` using a temporary directory.
