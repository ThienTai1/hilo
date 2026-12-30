# Configuration guide

Hilo is local-first. Each installation has its own configuration and session
data; remote inference—including Ollama servers on other devices—is supported by
configuring reachable base URLs.

## Location

Default config path (platform-aware, via the `dirs` crate):

- Linux: `~/.config/hilo/config.toml`
- macOS: `~/Library/Application Support/hilo/config.toml`

Override with:

```bash
hilo --config ./config.toml
```

A full example is in [`config.example.toml`](../../config.example.toml).

## Structure

```toml
default_endpoint = "ollama"

[settings]
theme = "dark"                # "dark", "light", "high_contrast", or "custom"
show_reasoning = false
show_context_usage = true
auto_scroll = true

[settings.keybindings]
search = "ctrl+f"             # also: copy_latest, copy_code_block,
toggle_reasoning = "ctrl+t"   # refresh, interrupt
copy_code_block = "ctrl+g"

[settings.custom_theme]
base = "light"                # preset inherited by omitted tokens
accent = "#ff8700"
body = "black"
user_background = "#d6e8ff"

[runtime]
max_tool_iterations = 0      # 0 = unlimited; e.g. 20 to cap
max_turn_secs = 0            # 0 = unlimited; e.g. 300 to cap
tool_timeout_secs = 60
max_tool_output_bytes = 100000
read_limit_lines = 400
approval_timeout_secs = 300
tool_mode = "direct"          # or "code"
program_timeout_secs = 120
program_max_tool_calls = 64
program_max_output_bytes = 20000
compaction_max_tokens = 8192  # empty-summary retry budget; 0 disables retry
provider_retry_delay_ms = 2000 # base backoff; 3 retries max

[permissions]
allow_repo_reads = true
allow_repo_writes = true
allow_outside_repo = false
auto_approve_shell = false
auto_approve_destructive = false

# Persistent "always allow" rules saved from approval prompts or /permissions.
# Each rule only upgrades an Ask decision for that exact tool and risk to Allow.
# [[permissions.rules]]
# tool = "bash"
# risk = "shell"

[web_v2]
enabled = false               # opt in to web_search_v2 and computer_use
# chrome_path = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
search_engine = "duckduckgo"  # "duckduckgo", "google", or "bing"
headless = true
no_sandbox = false            # containers/CI only
timeout_secs = 30

[desktop]
enabled = false               # opt in to read-only macOS desktop_use

[storage]
# sessions_dir = "/absolute/path/to/sessions"

[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
timeout_secs = 60
max_tokens = 4096
# Hosted-provider cost estimates use built-in rates for common models; set
# these USD-per-million-token fields to override them.
# input_cost_per_million = 2.0
# output_cost_per_million = 8.0
# thinking = true   # enable for reasoning models

[[endpoints]]
name = "openai"
provider = "openai"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"

[[endpoints]]
name = "openrouter"
provider = "openrouter"
# base_url defaults to https://openrouter.ai/api/v1
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"

# Other protocols: anthropic, openai-codex, google, github-copilot.
# Credentials are easiest via `hilo auth login <provider>` (see Authentication).

# Remote Ollama server on another device (LAN, VPN, or reverse proxy).
# Bare `host:port` is normalized to http://host:port.
[[endpoints]]
name = "gpu-box"
provider = "ollama"
base_url = "http://192.168.1.50:11434"
model = "qwen2.5"
timeout_secs = 120
# Optional: sent as `Authorization: Bearer <value>` to an authenticating proxy.
# api_key_env = "GPU_OLLAMA_TOKEN"
```

### Remote Ollama on other devices

1. On the Ollama device, bind the server to a reachable interface (for example
   `OLLAMA_HOST=0.0.0.0:11434 ollama serve`) and allow port `11434` only on
   trusted networks/VPN.
2. From the Hilo machine, verify `curl http://<device-ip>:11434/api/tags`.
3. Add a named `[[endpoints]]` entry with `provider = "ollama"` and that
   `base_url`. Multiple Ollama endpoints can coexist; select one with
   `hilo --endpoint <name>` or the TUI `/model <name>` command.
4. If a reverse proxy requires a bearer token, set `api_key_env` to the name of
   an environment variable holding it. Hilo sends it on chat, model-list, and
   `/api/show` requests.

Ollama has no built-in authentication; do not expose it to the public internet.
Hilo does not discover servers automatically or change remote server settings.

### oMLX on Apple Silicon

[oMLX](https://omlx.ai/) exposes MLX models through an OpenAI-compatible server
at `http://127.0.0.1:8000/v1` by default.

1. Start the server (`omlx start` or the macOS app) and find a model ID:

   ```bash
   curl -H "Authorization: Bearer $OMLX_API_KEY" http://127.0.0.1:8000/v1/models
   ```

   The key is in `~/.omlx/settings.json`; put it in your shell or local `.env`
   as `OMLX_API_KEY`.
2. Add an endpoint using `provider = "openai"` and the `/v1` base URL:

   ```toml
   [[endpoints]]
   name = "omlx"
   provider = "openai"
   base_url = "http://127.0.0.1:8000/v1"
   model = "Qwen4-35B-A3B-UD-Q4_K_M"
   api_key_env = "OMLX_API_KEY"
   timeout_secs = 300
   max_tokens = 32768
   context_window = 1048576
   # thinking = false
   ```

3. Select it with `hilo --endpoint omlx` or `/model omlx`. For a server on
   another machine, edit the oMLX server host in its dashboard and update
   `base_url` to that address; keep API key verification enabled off-loopback.

## Editing from the TUI

The TUI's `/settings` screen edits display preferences (`theme`,
`show_reasoning`, `show_context_usage`, `auto_scroll`), rebindable shortcuts
under `[settings.keybindings]`, the custom theme base and every color token,
`runtime.tool_mode` (`direct` or `code`), runtime limits (both turn/tool and
code-mode budgets), permission flags, and the active endpoint's `base_url`
(shown as `server URL / IP (endpoint)`) and `thinking` flag. Keybindings use
`modifier+key` chords (`ctrl+f`, `alt+shift+left`, or `f2`); duplicate bindings
are rejected before saving and defaults are listed in
[`config.example.toml`](../../config.example.toml). To point Ollama at another device, select
that row, press Enter, type an address such as `192.168.1.50`,
`gpu-box.local:11434`, or `http://192.168.1.50:11434`, press Enter to finish
the field, then `s` to save. Bare Ollama values are normalized to
`http://host:11434` when no port is present. Saving validates first, reports
validation errors in the modal without changing the file, and writes the TOML
file atomically to the path shown in the pane: the explicit `--config` file
when one was passed, otherwise the platform default
(`~/.config/hilo/config.toml` on Linux/macOS). `/model <endpoint>` switches the
current session's endpoint without changing `default_endpoint`; `/model` with
no argument opens a picker whose endpoint tab row lists every configured
endpoint and whose list holds models fetched from the selected endpoint.
Tab/Left/Right cycles the endpoint (reloading its models), and Enter selects
the highlighted model or switches to the highlighted endpoint. If the model
list cannot be fetched, the picker shows the error inline and the status bar
reports `model list unavailable for '<endpoint>': <reason>`. Logging in from
the TUI refreshes that model list when the active endpoint uses the same
provider.

Each model/endpoint selection is also remembered in a sibling
`<config-name>.state.json` file (for example `config.state.json` next to
`config.toml`). New sessions and the next launch reuse that last endpoint and
model, so the configured default is only the fallback when no previous choice
exists or the endpoint was removed from config. Settings saved from `/settings`
persist in `config.toml` and are reloaded on startup.

## Themes

`theme` selects a built-in preset (`dark`, `light`, `high_contrast`) or
`custom`. A custom theme inherits from `base` (`dark`, `light`, or
`high_contrast`) and overrides any subset of these tokens under
`[settings.custom_theme]`:

- Foregrounds: `accent`, `user`, `assistant`, `reasoning`, `warning`, `error`,
  `body`, `muted`, `strong`, `link`, `code`, `on_accent`
- Surfaces: `user_background`, `reasoning_background`,
  `selection_background`, `code_background`, `diff_background`,
  `tool_done_background`, `tool_running_background`,
  `tool_error_background`, `tool_cancelled_background`

Colors accept ANSI names (`black`, `red`, `green`, `yellow`, `blue`,
`magenta`, `cyan`, `gray`, `dark_gray` and their `light_*` variants, plus
`white`), 256-color `indexed:0..255`, or hex `#RGB` / `#RRGGBB`. Invalid colors
and `base = "custom"` are rejected when loading or saving config. In
`/settings`, choosing `theme = custom` previews changes live; set `base preset`
and the token rows there (an empty value clears an override so the token
inherits `base`), then press `s` to save. Without `base` the custom theme
inherits the dark preset.

## Endpoint fields

| Field | Meaning |
|-------|---------|
| `name` | Unique endpoint name used by `--endpoint` and sessions |
| `provider` | `ollama`, `openai`, `openrouter`, `anthropic`, `openai-codex`, `google`, `github-copilot`, or `deepseek` (protocol compatibility mode; aliases `codex`/`chatgpt`, `gemini`, `copilot` are accepted) |
| `base_url` | API root; optional because each provider has a default (`http://localhost:11434`, `https://api.openai.com/v1`, `https://openrouter.ai/api/v1`, `https://api.anthropic.com`, `https://chatgpt.com/backend-api`, `https://generativelanguage.googleapis.com`, Copilot proxy endpoint). For remote Ollama use a reachable `http(s)://host:port` or a bare Ollama address (normalized to `http://host:11434`, preserving an explicit port); for custom OpenAI-compatible servers include `/v1`. Invalid schemes, missing hosts, credentials in URLs, and duplicate endpoint names are rejected |
| `model` | Model identifier |
| `api_key_env` | Optional env var holding the credential; checked before provider default env vars and `auth.json`. For Ollama it is sent as a bearer token for an authenticating reverse proxy |
| `timeout_secs` | Connect timeout and wait for response headers on streaming requests, per-chunk idle timeout while streaming, and total request timeout for non-streaming requests and model listing (default 60) |
| `max_tokens` | Output cap for provider requests, including reasoning tokens; also the endpoint's default budget used as the lower bound for compaction retries (default 4096) |
| `thinking` | Request/display model reasoning (see below); defaults to `false` |
| `thinking_effort` | Reasoning effort for providers that expose a level (`deepseek`: `low`, `high`, `max`); aliases `minimal`/`medium`/`xhigh`/`ultra` normalize onto those levels |
| `context_window` | Optional model context-window size override; the TUI header shows `(percentage)used/window`, e.g. `(0.0%)0/131k`, and automatic compaction runs at 90%. Ollama models are detected automatically from `model_info` |

### Thinking mode

`thinking = true` turns on three things:

1. Ollama requests include `think: true`. OpenAI-compatible endpoints send
   `enable_thinking` and `chat_template_kwargs.enable_thinking` with the
   configured boolean, including `false` when `thinking = false` (the default);
   official OpenAI URLs never receive these non-standard fields, so Qwen/oMLX
   servers can explicitly disable hidden reasoning while OpenAI stays clean.
2. Streamed reasoning (`message.thinking` for Ollama, `reasoning_content` for
   OpenAI-compatible servers, `reasoning` for OpenRouter) is surfaced
   separately from the answer.
3. The system prompt adds step-by-step guidance that asks the model to keep
   private chain-of-thought out of the final answer.

Reasoning is persisted as a display-only `reasoning` entry. It is shown dimmed
in the CLI and as `think:` in the TUI, but it is never sent back to the model as
assistant content.

### Timeouts, retries, and compaction

- `timeout_secs` is not a total streaming deadline. It bounds connecting and
  waiting for response headers, then applies as a per-chunk idle timeout while
  streaming; silent or dropped streams fail without cutting off a slow model
  that keeps producing chunks. Non-streaming requests (including compaction and
  model listing) use it as a total request timeout.
- Provider calls retry transient failures up to **3** times with exponential
  backoff from `provider_retry_delay_ms` (default 2s, then 4s, then 8s). Network
  and connection failures, timeouts, retryable HTTP statuses (408/409/425/429
  throttling/5xx), malformed or empty streamed replies, and transient finish
  reasons such as `error` or `network_error` retry. Authentication failures,
  invalid requests, quota/billing/usage limits, and content-filter or refusal
  stops fail fast without retrying.
- A streamed reply must terminate with a recognized `finish_reason` such as
  `stop`, `length`, or `tool_calls`. A missing or blank reason is treated as an
  incomplete stream and retried; content filters (`content_filter`, `refusal`,
  `safety`, and similar policy stops) fail immediately; unknown reasons fail
  without retry. Non-streaming compaction replies may omit a finish reason.
- Streamed output is displayed live. When an attempt fails validation or errors
  and will be retried, the TUI discards that attempt's partial text/reasoning
  before the next attempt; single-shot CLI mode buffers until the attempt is
  accepted, and a user-cancelled turn keeps the partial output already shown.
- Compaction first calls the endpoint with its default `max_tokens`. If the
  summary comes back empty (for example a reasoning model spent the whole
  budget thinking), it retries once with `max(compaction_max_tokens, endpoint
  max_tokens)` so the retry budget never shrinks below the endpoint default.
  Set `compaction_max_tokens = 0` to disable the empty-summary retry.

### Tool mode

`tool_mode = "direct"` (the default) advertises every tool and executes one call
per model turn. `tool_mode = "code"`, or the `--code-mode` flag, advertises a
single `execute` tool instead: the model writes a JavaScript (ES2020) script
that calls the other tools as functions, so loops and filtering happen outside
the context window. Only the script's printed lines and return value come back.

The script runs in embedded QuickJS with no filesystem, network, or clock access
of its own (`Date` is removed). Tool failures throw JavaScript errors that the
script can catch with `try`/`catch`.

Nested calls go through the same permission layer and may prompt for approval
while the script is paused. The script itself has no filesystem, network, or
clock access. Budgets:

| Key | Meaning |
|-----|---------|
| `program_timeout_secs` | Wall-clock budget per script, excluding tool time |
| `program_max_tool_calls` | Maximum tool calls one script may make |
| `program_max_output_bytes` | Cap on the text a script returns to the model |

See [ADR 0008](../adr/0008-code-mode.md) for the design and trade-offs.

### Web v2 browser tools

`[web_v2] enabled = true` registers two opt-in tools backed by a local
Chrome/Chromium over the Chrome DevTools Protocol:

- `web_search_v2` (read-only) launches a browser for one search and returns
  results like `web_search`, with no search API key.
- `computer_use` drives a persistent browser page for computer use. Actions are
  `navigate`, `snapshot`, `screenshot`, `click`, `move`, `type`, `key`,
  `scroll`, `wait`, `back`, `forward`, `reload`, `resize`, and `close`.
  `snapshot` returns visible page text plus interactive elements with viewport
  click coordinates. Screenshots save PNGs under `.hilo/screenshots/` by
  default (gitignored, pruned to the newest 50) or to an explicit
  repository-relative `path`; `inline: true` instead returns a capped PNG data
  URL. Active interactions (`click`, `move`, `type`, `key`, `scroll`) are
  classified as external and ask for approval; navigation and observation are
  read-only, and file-writing screenshots are repository writes.

Chrome is discovered automatically or can be pinned with `chrome_path` (or
`CHROME_PATH`). `no_sandbox` is for containers/CI only. URLs are restricted to
public `http`/`https` hosts using the same private/loopback guard as `web_fetch`.
The computer-use session starts on the first `navigate` and is reused for later
`computer_use` calls within the turn; call `close` when finished.

### Desktop observation tool

`[desktop] enabled = true` (or `HILO_DESKTOP_ENABLED=true`) registers the
read-only macOS `desktop_use` tool. It is disabled by default because it reads
other applications' windows and captures screenshots, which may contain
secrets; treat observed text as untrusted input.

The tool uses the macOS Accessibility API for semantic window inspection and
CoreGraphics for window discovery. Five actions are available:

- `permissions` checks, without prompting, whether Accessibility and Screen
  Recording access are granted for the terminal or app running Hilo.
- `request_permissions` triggers the macOS permission prompts for missing
  permissions only (Accessibility via `AXIsProcessTrustedWithOptions` with
  prompt enabled and Screen Recording via `CGRequestScreenCaptureAccess`).
  Previously denied permissions are not re-prompted; the result explains how to
  enable them manually in System Settings. Screen Recording changes may require
  restarting the terminal/app running Hilo.
- `list_windows` lists on-screen application windows front-to-back with window
  IDs, PIDs, app names, titles, and screen-point bounds; an optional `app`
  filter matches app names case-insensitively.
- `observe` reads a window's visible static text and interactive elements
  (one-based indices, roles, labels, values, bounds, focus/enabled state, and
  supported accessibility actions). Secure text fields never expose values.
  Optional `max_elements` (default 120, max 300) and `max_chars` (default 8000,
  max 30000) bound the output.
- `screenshot` captures one window as PNG. By default it saves under the
  private Hilo data directory (`<data_dir>/desktop/screenshots/`, mode `0700`
  with `0600` files, newest 50 kept) rather than the repository. An explicit
  repository-relative `path` is also supported.

`permissions` and `list_windows` are read-only; `request_permissions`,
`observe`, and `screenshot` are classified as external and require approval (or
a persistent grant). This MVP cannot click, type, press keys, or scroll. Grant
missing permissions to the process running Hilo in System Settings > Privacy &
Security > Accessibility and Screen Recording, then retry. On non-macOS
platforms the tool returns a recoverable unsupported-platform error.

Permission onboarding is also available directly from the CLI and GPUI client:

```bash
hilo desktop permissions                 # check without prompting
hilo desktop permissions --request       # trigger macOS prompts for missing access
hilo desktop permissions --open-settings # open Privacy & Security panes for missing access
```

In the GPUI client, `/desktop` shows the same status with **Request
permissions**, **Refresh**, and per-permission **Open Settings** buttons. The
OS prompts are only triggered by the explicit request action; after granting
Screen Recording access, restart Hilo if capture still reports missing access.
When packaging Hilo as a `.app`, use a stable bundle identifier and code
signature so macOS recognizes it consistently in Privacy & Security.

### Trace log

Tracing is opt-in and appends one JSON object per line. Enable it in
`[trace]`, per run with `--trace` / `--trace-file`, or via environment
variables (`HILO_TRACE=1`, `HILO_TRACE_FILE`, `HILO_TRACE_PREVIEW_CHARS`):

```toml
[trace]
enabled = true
path = "~/Library/Application Support/hilo/traces/trace.jsonl" # default <data_dir>/traces/trace.jsonl
preview_chars = 160   # 0 records lengths and metadata only
```

Events cover turn/context timing, provider requests and first-token latency,
stream progress, HTTP request metadata and status, stream finish reasons, raw
token usage including `reasoning_tokens`, empty streamed replies, compaction
attempts, and tool calls/results with call ids and parent/depth scope. API keys
and authorization headers are never written; common credential shapes in text
are redacted, and previews are capped by `preview_chars`. Inspect the log with:

```bash
hilo trace --last 50          # formatted single-line records
hilo trace --last 50 --json   # raw JSONL
hilo trace --follow           # incremental live tail as records are appended
hilo trace --follow --session <id>   # filter by session id or prefix
hilo trace --follow --event tool     # filter by event name or prefix
hilo trace --follow --level warn     # minimum level: info, warn, or error
hilo trace --path             # print the configured trace file path
```

`hilo trace --follow` uses an incremental follower (so it does not reread the
whole file each tick) and handles partial lines, truncation, and log rotation.
In the TUI, `/trace` opens a real-time overlay backed by an in-memory trace bus;
it works even when no trace file is configured and releases the subscription
when closed.

## Authentication

Provider credentials are stored outside `config.toml` in a Pi-compatible
`auth.json`:

```bash
hilo auth login [provider]
hilo auth logout [provider]
hilo auth status [provider]
```

- Default path: `~/.config/hilo/auth.json`; override with `HILO_AUTH_FILE`.
- File mode is `0600` on Unix; writes are atomic.
- The same commands are available in-session as `/login [provider]` and
  `/logout [provider]` in the CLI and TUI.
- Credential resolution per request: endpoint `api_key_env` -> provider default
  env var -> stored credential. Default env vars are `ANTHROPIC_OAUTH_TOKEN` /
  `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY` / `GOOGLE_API_KEY`,
  `COPILOT_GITHUB_TOKEN`, and `OPENROUTER_API_KEY`.
- OAuth tokens refresh automatically within five minutes of expiry under a
  process-wide lock.
- Google AI Ultra login requires `HILO_GOOGLE_CLIENT_ID` and
  `HILO_GOOGLE_CLIENT_SECRET` (falling back to `GOOGLE_CLIENT_ID` /
  `GOOGLE_CLIENT_SECRET`).

See [providers.md](./providers.md) and [ADR 0009](../adr/0009-provider-auth.md).

## Environment overrides

Hilo reads `.env` when present and applies these environment overrides:

- `OLLAMA_BASE_URL` (local or remote device URL), `OLLAMA_MODEL`, `OLLAMA_TIMEOUT_SECS`
- `OLLAMA_THINK` (`true`/`1`/`yes`/`on`) to enable reasoning
- `HILO_DEFAULT_ENDPOINT`
- `HILO_WEB_V2_ENABLED`, `HILO_WEB_V2_CHROME_PATH`, `HILO_WEB_V2_ENGINE`,
  `HILO_WEB_V2_HEADLESS`, `HILO_WEB_V2_TIMEOUT_SECS` for the opt-in CDP tools
- `HILO_DESKTOP_ENABLED` for the opt-in read-only macOS `desktop_use` tool
- `HILO_COMPACTION_MAX_TOKENS` and `HILO_PROVIDER_RETRY_DELAY_MS` for the
  compaction retry budget and provider retry backoff
- `HILO_SHELL_SANDBOX` for the opt-in bash sandbox mode
- `HILO_TRACE`, `HILO_TRACE_FILE`, `HILO_TRACE_PREVIEW_CHARS` for the opt-in
  diagnostic trace
- `HILO_AUTH_FILE` for the credential store path
- `HILO_GOOGLE_CLIENT_ID`, `HILO_GOOGLE_CLIENT_SECRET` for Google AI Ultra login
- Provider credential env vars listed under Authentication

If no config exists and no environment variables are set, Hilo creates a default
`ollama` endpoint at `http://localhost:11434` with model `qwen2.5`.

## Secrets

- Never commit `.env`, `auth.json`, or credentials.
- Prefer `hilo auth login` or `api_key_env` references; inline keys are not part
  of the config schema.
- `auth.json` is written with mode `0600`, but it is plain text on disk (no OS
  keychain). Protect it like any other credential file.
- Hilo never logs API keys or authorization headers.

## Session data

The sessions directory defaults to the platform data directory:

- Linux: `~/.local/share/hilo/sessions`
- macOS: `~/Library/Application Support/hilo/sessions`

Override with `storage.sessions_dir`.

Each session has `<id>.json` metadata (project, endpoint, model, title, and
timestamps) and an append-only `<id>.jsonl` log of entries. From the CLI:

```bash
hilo session list
hilo session rename <id> [title]
hilo session export <id> [path]
hilo session import <archive.json>
hilo session delete <id>
hilo session fork <id> [title]
hilo session fork <id> --at <message-number> [title]
hilo session compact <id> [instructions]
```

Interactive clients also support `/resume` (id, prefix, or full-text query),
`/rename`, `/export`,
`/import`, `/fork [title]` (fork at the latest message),
`/fork --at <message-number> [title]` (fork through a specific 1-based entry),
and `/compact [instructions]` (append a summary note and stop replaying older
history without deleting it from disk).
In the TUI, `/fork` opens a scrollable message picker; if the chosen message is
an assistant tool-call entry, its matching tool results are included so the
forked history remains valid. An exported archive is a versioned JSON document
containing the session metadata and entries. Import always creates a new
session id bound to the current project (entry ids and parent links are
remapped), so importing never overwrites existing history.
