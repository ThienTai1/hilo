# Tools and permissions

MCP configuration and /mcp commands are documented in
[the MCP guide](mcp.md).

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
| `grep` | `pattern`, optional `path`, `glob`, `ignore_case` | Regex search over repository text files; returns `path:line: text` matches, skipping binary and oversized files (max 200 matches) |
| `glob` | `pattern`, optional `path`, `max_results` | Match repository-relative paths (`*`, `?`, `**`); max 200 results |
| `bash` | `command`, `timeout_secs` | `sh -c`, captured output, exit status |
| `web_search` | `query`, `max_results` | TinyFish TinySearch; returns titles, URLs, and snippets (max 10). Set `TINYFISH_API_KEY` in the environment. |
| `web_fetch` | `url`, `format`, `timeout_secs` | GET an HTTP(S) URL; HTML to `markdown` (default), `text`, or raw `html` |
| `ask_user` | `questions` (1–5 each with 2–6 `options`, optional `multi_select` / `allow_custom`) | Prompt the user for choices and an optional custom/follow-up answer; returns structured JSON |

`ask_user` is read-only and handled by the agent through `AgentUi::ask_user`
instead of doing I/O inside the tool. The TUI renders a modal with arrows/Enter,
Space toggling and `Other` custom input; the CLI prints numbered choices. The
default `AgentUi` implementation returns no answers, so non-interactive clients
dismiss the question and the model receives a recoverable error result. A
question prompt can be dismissed (`Esc`), timed out (using
`approval_timeout_secs`), or interrupted with turn cancellation; timeout and
cancellation close the modal through `on_question_closed`.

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
   directory. The CLI asks `y/N/a/p`; the TUI offers `y`/Enter (allow), `a`
   (always allow for this session), `p` (always allow and save), and `n`/Esc
   (reject).
4. `AlwaysAllow` records a session-scoped grant in Agent Core for that tool and
   risk. `AlwaysAllowPersistent` records the same grant in memory and saves it
   as a rule under `[[permissions.rules]]` in the configuration file, so it
   survives restarts. Persistent rules only upgrade `Ask` to `Allow`; a policy
   `Deny` still wins. In the TUI, `/permissions` lists session grants and
   persistent rules, lets you revoke or clear either set, and toggles the four
   policy flags (saved to config for future turns).
5. A denial is returned to the model as an error tool result, not a crash.
6. On timeout or cancellation, the approval prompt is closed and a structured
   result is still recorded.

In non-interactive mode (`--print`), approvals are denied automatically and the
model is told so.

## Shell safety

- By default `bash` runs with your OS user's permissions; Hilo is not a
  security boundary on its own.
- Timeouts and output limits are enforced, and the whole child process group
  is killed on timeout or cancellation.
- The command is shown before execution.
- Opt in to repo-only sandboxing with `[runtime] shell_sandbox = "repo"` or
  `HILO_SHELL_SANDBOX=repo`. Shell writes are then confined to the repository
  root, system temp directories, and `/dev/null` while reads and network
  access continue to work. On macOS this uses `sandbox-exec`; on Linux it
  prefers `bubblewrap` and otherwise uses Landlock. If the requested sandbox
  is unavailable, the command fails closed instead of running unsandboxed.
- Shell output includes `[sandbox: repo-only]` when the mode is active so the
  model and user can see that confinement applied.

## Adding a tool

1. Implement `Tool` in `src/tools/`.
2. Register it in `tools::default_registry()`.
3. Add schema, risk, and timeout handling. Tools that need structured user
   input can override `Tool::question` and let the agent route it through
   `AgentUi::ask_user`.
4. Add a test in `tests/tools.rs` using a temporary directory.
