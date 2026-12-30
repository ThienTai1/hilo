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

### Opt-in web v2 tools

With `[web_v2] enabled = true` in config (or `HILO_WEB_V2_ENABLED=true`), Hilo
also registers two Chrome DevTools Protocol tools that are not part of the
default registry:

| Tool | Arguments | Behaviour |
|------|-----------|-----------|
| `web_search_v2` | `query`, optional `max_results` | Keyless headless-Chrome search using DuckDuckGo (default), Google, or Bing; returns titles, URLs, and snippets (max 10) |
| `computer_use` | `action` plus action-specific fields | Persistent browser computer use over CDP; see actions below |

`computer_use` actions:

- `navigate` (`url`) starts or reuses the browser session and opens a public
  HTTP(S) URL.
- `snapshot` (optional `max_chars`, default 8000, max 30000) returns visible page
  text and up to 120 visible interactive elements with one-based indices,
  accessible labels, viewport click coordinates `(x, y)`, sizes, focus state,
  and links.
- `screenshot` captures a PNG and saves it under `.hilo/screenshots/`
  (auto-named, gitignored, newest 50 kept). Provide repository-relative `path`
  to save elsewhere (parent directories are created), or set `inline: true` to
  skip writing a file and return a capped base64 PNG data URL instead. `path`
  and `inline: true` cannot be combined.
- `click` (`x`, `y`, optional `button` `left`/`middle`/`right`, optional
  `clicks` 1–3), `move` (`x`, `y`), and `scroll` (optional `x`/`y` anchor,
  `delta_x`, `delta_y`) drive the mouse; omitted scroll coordinates target the
  viewport centre.
- `type` (`text`) inserts text at the current focus, and `key` (`key`, optional
  `modifiers` array of `ctrl`/`alt`/`shift`/`meta`) presses one key such as
  `Enter`, `Tab`, `Escape`, `ArrowDown`, or `a`.
- `wait` (optional `millis`, default 1000, max 15000), `back`, `forward`,
  `reload`, `resize` (`width`, `height` 200–4096), and `close` manage the page
  and session.

`web_search_v2`, navigation, snapshots, inline-only screenshots, and session
management are `ReadOnly`. Active interactions (`click`, `move`, `type`, `key`,
`scroll`) are `External` and ask for approval; file-writing screenshots
(default or with `path`) are `RepositoryWrite`. Inline screenshots are capped at
64 KiB raw / the tool output budget. The browser session lasts for the current
turn, so call `close` when finished. Both tools reject non-public URLs and
require a local Chrome/Chromium executable (`web_v2.chrome_path` or
auto-discovery).

### Opt-in desktop tool

With `[desktop] enabled = true` (or `HILO_DESKTOP_ENABLED=true`), Hilo registers
the read-only macOS `desktop_use` tool. It is separate from browser
`computer_use` and is disabled by default.

| Action | Arguments | Behaviour | Risk |
|--------|-----------|-----------|------|
| `permissions` | none | Check Accessibility and Screen Recording access without prompting | Read-only |
| `request_permissions` | none | Prompt macOS for only the missing permissions; report manual Settings steps for previously denied access | External (asks) |
| `list_windows` | optional `app` | List on-screen windows with IDs, PIDs, app names, titles, and bounds | Read-only |
| `observe` | `window_id`, optional `max_elements` (default 120, max 300), `max_chars` (default 8000, max 30000) | Read visible static text and interactive accessibility elements with labels, values, bounds, focus/enabled state, and supported actions; secure fields are redacted | External (asks) |
| `screenshot` | `window_id`, optional repository-relative `path` | Capture a window as PNG to the private Hilo data directory by default, or to an explicit repository path | External (asks) |

Automatic screenshots live under `<data_dir>/desktop/screenshots/` (mode
`0700`, files `0600`, newest 50 kept), outside the repository. Use
`request_permissions` to trigger macOS prompts for missing permissions; grant
previously denied Accessibility or Screen Recording access manually in System
Settings > Privacy & Security. Screen Recording changes may require restarting
the terminal/app running Hilo. The GPUI `/desktop` panel and
`hilo desktop permissions [--request] [--open-settings]` expose the same
permission check, prompt, and System Settings deep-link flow outside the agent
tool. Observed window text may contain sensitive or prompt-injection content
and is returned to the model as untrusted data. Active desktop input (click,
type, key, scroll) is not implemented yet.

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
