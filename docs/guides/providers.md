# Provider setup guide

Hilo talks to models through a provider-independent contract
(`src/provider/types.rs`). These adapters ship today:

- `ollama` — Ollama `/api/chat` (local or remote)
- `openai` — OpenAI-compatible `/chat/completions` and `/models`
- `openrouter` — OpenRouter `/chat/completions` (OpenAI-compatible with defaults
  and app headers)
- `anthropic` — Anthropic Messages API (API key or Claude Pro/Max OAuth, also
  used for Copilot Claude models)
- `openai-codex` — OpenAI Codex Responses API for ChatGPT Plus/Pro OAuth
- `google` — Google Gemini Generative Language API (Gemini API key or Google AI
  Ultra OAuth with DPoP)
- `github-copilot` — GitHub Copilot catalog/token wrapper that routes Claude
  models to the Anthropic Messages adapter and other models to the
  OpenAI-compatible adapter
- `deepseek` — DeepSeek's OpenAI-compatible `/chat/completions` and `/models`
  API with its own `deepseek` credential slot

All support streaming text, streamed tool calls, usage reporting, and
error propagation. All normalise model reasoning into `StreamEvent::Reasoning`
when the endpoint supplies it (persisted for display only and never replayed as
assistant content). Every adapter can list models for the TUI `/model` picker.

Shared reliability behaviour: `timeout_secs` bounds connect/response headers
and per-chunk stream idleness (not the whole streaming duration); transient
network/timeout/throttling/5xx failures, empty or incomplete streams, and
retryable finish reasons retry up to three times with exponential backoff;
auth, quota/billing, invalid-request, and content-filter/refusal failures fail
fast. See [Timeouts, retries, and compaction](./configuration.md#timeouts-retries-and-compaction).

## Authentication

Credentials live in a Pi-compatible `auth.json` at
`~/.config/hilo/auth.json` (override with `HILO_AUTH_FILE`). Writes are atomic
and the file is chmod `0600` on Unix. No OS keychain is used.

```bash
hilo auth login [provider]       # interactive picker or specific provider
hilo auth login claude --api-key # force API-key login where both exist
hilo auth login google --no-browser
hilo auth logout [provider]
hilo auth status [provider]
```

Provider IDs and aliases:

| Provider ID | Aliases | Login methods |
|-------------|---------|---------------|
| `anthropic` | `claude` | API key, Claude Pro/Max OAuth |
| `openai` | — | API key |
| `openai-codex` | `codex`, `chatgpt` | ChatGPT Plus/Pro OAuth (browser or device code) |
| `google` | `gemini` | Gemini API key, Google AI Ultra OAuth |
| `github-copilot` | `copilot` | API token, GitHub device OAuth |
| `openrouter` | — | API key, OpenRouter OAuth |
| `deepseek` | — | API key |

The same login/logout commands are available inside the interactive CLI
(`/login [provider]`, `/logout [provider]`) and the TUI (`/login [provider]`,
`/logout [provider]`). In the TUI, logging in refreshes the model list for the
active endpoint if its provider matches.

### Credential resolution

Per request, Hilo resolves auth in this order:

1. The endpoint's explicit `api_key_env`, when set and non-empty.
2. The provider's conventional environment variable:
   `ANTHROPIC_OAUTH_TOKEN` / `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`,
   `GEMINI_API_KEY` / `GOOGLE_API_KEY`, `COPILOT_GITHUB_TOKEN`,
   `OPENROUTER_API_KEY`.
3. The stored credential in `auth.json`.

OAuth credentials are refreshed automatically under a process-wide lock when
they are within five minutes of expiry, so refreshed tokens and Copilot's
dynamic proxy base URL always apply.

### Google AI Ultra setup

Google's AI Ultra OAuth flow requires a Google Desktop OAuth client approved for
the plan. Supply it through the environment before running `hilo auth login
google`:

```bash
export HILO_GOOGLE_CLIENT_ID="..."
export HILO_GOOGLE_CLIENT_SECRET="..."
```

`GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` are accepted as fallbacks. The
client values, DPoP key, and DPoP nonce are stored with the OAuth credential in
`auth.json` so refresh works across restarts.

## Ollama

```toml
[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
timeout_secs = 60
```

### Ollama on another device

Ollama servers on other devices use the same `/api/chat`, `/api/tags`, and
`/api/show` protocol. Hilo needs a reachable `base_url`, usually a LAN IP,
hostname, VPN address, or TLS reverse proxy.

On the machine that runs Ollama, bind it to an interface reachable from your
network and allow the port through the host firewall for trusted networks only:

```bash
OLLAMA_HOST=0.0.0.0:11434 ollama serve
```

From the machine running Hilo, confirm the server is reachable and has the
model installed:

```bash
curl http://192.168.1.50:11434/api/tags
```

Configure one or more remote servers as named endpoints:

```toml
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"

[[endpoints]]
name = "gpu-box"
provider = "ollama"
base_url = "http://192.168.1.50:11434"
model = "qwen2.5"
timeout_secs = 120

[[endpoints]]
name = "studio"
provider = "ollama"
base_url = "http://studio.local:11434"
model = "llama3.2"
```

`https://` URLs, IPv6 literals such as `http://[fd00::10]:11434`, and bare
Ollama addresses are accepted. Bare values get `http://`; when no port is
given (for example `192.168.1.50` or `studio.local`), Ollama's default port
`11434` is appended. Trailing slashes are removed. Invalid schemes, missing
hosts, embedded credentials, query/fragment URLs, and duplicate endpoint names
are rejected at startup.

Select a server for a run with `hilo --endpoint gpu-box --tui`, or switch the
current TUI session with `/model gpu-box`. Pressing Enter on `/model` lists
models fetched from whichever endpoint is active; select a model to keep using
that server for the session. The choice is remembered for new sessions.

You can also configure the address from inside the TUI. Open `/settings`,
select the `server URL / IP (endpoint)` row, press Enter to edit, type an
address such as `192.168.1.50`, `gpu-box.local:11434`, or
`http://192.168.1.50:11434`, press Enter to commit the field, then `s` to save.
Hilo normalizes and validates the URL, atomically rewrites the config, and
rebuilds the active provider. Invalid addresses keep the modal open with an
error and leave the config unchanged. Clearing the field cancels the edit;
saving an empty address is rejected. In the config file itself, an omitted or
empty `base_url` still falls back to the provider default
(`http://localhost:11434` for Ollama).

### Authenticated remote Ollama

Ollama itself has no built-in user authentication. If you put it behind a
reverse proxy that checks a bearer token, reference the token through an
environment variable on the endpoint:

```toml
[[endpoints]]
name = "gpu-box"
provider = "ollama"
base_url = "https://gpu.example.internal"
model = "qwen2.5"
api_key_env = "GPU_OLLAMA_TOKEN"
```

Hilo sends `Authorization: Bearer <value>` on chat, model-list, and `/api/show`
requests. If `api_key_env` is set but the variable is missing or empty, Hilo
reports an authentication error before making the request.

> Only expose Ollama on trusted networks, a VPN, or behind an authenticating TLS
> reverse proxy. Do not publish port `11434` to the public internet.

Tool calling requires a model that supports it. If the model ignores tools,
Hilo cannot force a tool call.

For reasoning models, add `thinking = true`:

```toml
[[endpoints]]
name = "ollama"
provider = "ollama"
base_url = "http://localhost:11434"
model = "deepseek-r1:8b"
thinking = true
```

Hilo then sends `think: true` and renders `message.thinking` separately from the
answer. Use the corresponding environment override `OLLAMA_THINK=true` when
relying on the auto-created Ollama endpoint.

## OpenAI and compatible servers

```toml
[[endpoints]]
name = "openai"
provider = "openai"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"
```

Log in with `hilo auth login openai`, or set the key in your environment or
`.env`:

```bash
export OPENAI_API_KEY="..."
```

Other compatible servers (for example local gateways) can be used by pointing
`base_url` at their `/v1` root and supplying a key if required. `base_url` is
optional and defaults to `https://api.openai.com/v1`. Model listing uses
`GET /models`.

Reasoning-capable compatible servers (for example DeepSeek, Qwen, or oMLX)
stream `reasoning_content` or `reasoning` deltas; Hilo reads those
automatically and unfolds them in the reasoning channel. For non-official
OpenAI-compatible servers, `thinking = true` or `thinking = false` sends
`enable_thinking` and `chat_template_kwargs.enable_thinking` with that boolean,
so Qwen/oMLX-style servers can explicitly disable hidden reasoning. Official
OpenAI URLs never receive these non-standard fields, and other unknown request
fields are not sent. For slow local reasoning models, raise `timeout_secs` (for
example `300`) and `max_tokens` (for example `32768`) so the answer is not cut
off or squeezed out by reasoning tokens.

## OpenRouter

```toml
[[endpoints]]
name = "openrouter"
provider = "openrouter"
# base_url defaults to https://openrouter.ai/api/v1
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"
```

Log in with `hilo auth login openrouter` (API key or browser OAuth), or set the
key in your environment or `.env`:

```bash
export OPENROUTER_API_KEY="..."
```

The `openrouter` provider uses the OpenAI-compatible wire format but adds the
OpenRouter-specific pieces:

- `base_url` is optional and defaults to `https://openrouter.ai/api/v1`.
- A missing key fails with a clear error before any request is sent.
- Requests carry `X-Title: Hilo` for OpenRouter app attribution.
- Streaming asks for `stream_options.include_usage` so token usage is reported.
- OpenRouter errors (`{"error": {"message", "code"}}`) are shown as their
  message instead of raw JSON.
- Reasoning models stream `reasoning` deltas, which appear on the reasoning
  channel.

Use `model` with the provider prefix OpenRouter expects (for example
`openai/gpt-4o-mini` or `anthropic/claude-sonnet-4`). Tool calling depends on
the selected model. As with any gateway, OpenRouter can also be configured with
`provider = "openai"` and an explicit `base_url`; the dedicated provider is just
less repetition.

## Anthropic (Claude)

```toml
[[endpoints]]
name = "claude"
provider = "anthropic"
# base_url defaults to https://api.anthropic.com
model = "claude-sonnet-4-5"
# api_key_env = "ANTHROPIC_API_KEY"
max_tokens = 4096
# thinking = true
```

Log in with `hilo auth login anthropic` and choose an API key or Claude Pro/Max
OAuth, or set `ANTHROPIC_API_KEY` / `ANTHROPIC_OAUTH_TOKEN`. The adapter sends
Anthropic Messages requests with tool-use blocks and stream events.

- API-key auth uses `x-api-key` and `anthropic-version: 2023-06-01`.
- OAuth auth uses `Authorization: Bearer`, the Claude Code identity system
  block, Claude Code beta headers, and maps Hilo tool names to/from the Claude
  Code canonical tool names.
- `thinking = true` enables the thinking budget (when `max_tokens > 1024`) and
  the interleaved-thinking beta header, and streams thinking deltas on the
  reasoning channel.
- Model listing uses `GET /v1/models` and returns model IDs.

## OpenAI Codex (ChatGPT Plus/Pro)

```toml
[[endpoints]]
name = "codex"
provider = "openai-codex"
# base_url defaults to https://chatgpt.com/backend-api
model = "gpt-5-codex"
max_tokens = 4096
# thinking = true
```

Log in with `hilo auth login openai-codex` and choose browser login or device
code. The adapter uses the Codex Responses endpoint (`/codex/responses`) with
the `chatgpt-account-id` header, `store: false`, streaming responses, and
`function_call` / `function_call_output` replay. `thinking = true` requests
medium reasoning effort with summary output. Model listing returns the
configured Codex model.

## Google Gemini

```toml
[[endpoints]]
name = "gemini"
provider = "google"
# base_url defaults to https://generativelanguage.googleapis.com
model = "gemini-2.5-pro"
# api_key_env = "GEMINI_API_KEY"
max_tokens = 4096
# thinking = true
```

Log in with `hilo auth login google` (Gemini API key or Google AI Ultra OAuth;
see the Google setup section above), or set `GEMINI_API_KEY` / `GOOGLE_API_KEY`.

- Requests use the Generative Language `v1beta` API with `generateContent` or
  `streamGenerateContent?alt=sse`.
- Tools use `functionDeclarations` with `parametersJsonSchema`.
- Gemini 3 models (and Claude/GPT-OSS models served by Google) require thought
  signatures for function calls; Hilo preserves and sends them when present.
- `thinking = true` requests thought summaries and streams them on the reasoning
  channel.
- Model calls use the OAuth bearer token directly; DPoP is only used against
  Google's token endpoint during login/refresh.
- Model listing uses `GET /v1beta/models`.

## GitHub Copilot

```toml
[[endpoints]]
name = "copilot"
provider = "github-copilot"
# base_url defaults to the proxy endpoint derived from the token
model = "gpt-5"
max_tokens = 4096
```

Log in with `hilo auth login github-copilot` (device OAuth or API token), or set
`COPILOT_GITHUB_TOKEN`. Hilo exchanges the GitHub token for a short-lived Copilot
token, refreshes it automatically, and derives the API proxy base URL from the
token's `proxy-ep` claim.

- Copilot editor headers (`User-Agent`, `Editor-Version`,
  `Editor-Plugin-Version`, `Copilot-Integration-Id`, `X-Initiator`,
  `Openai-Intent`, `X-GitHub-Api-Version`) are added automatically.
- Models whose ID is `claude*` or contains `/claude` are routed through the
  Anthropic Messages adapter on Copilot's base URL.
- Other models use the OpenAI-compatible `/chat/completions` adapter.
- Model listing uses the account catalog (`/models`), filtered by
  `capabilities.supports.tool_calls` and disabled policy state.

## Choosing an endpoint

- `--endpoint <name>` selects the endpoint for a **new** session.
- A resumed session uses the endpoint stored in its metadata.
- `default_endpoint` in config is used when no flag is given.
- In the TUI, `/model <endpoint>` switches the current session's endpoint.
  `/model` with no argument opens a picker of models fetched from the active
  endpoint and updates only the current session's model.

```bash
hilo --endpoint openai
hilo --endpoint ollama --print "list the top-level modules"
```

## Troubleshooting

| Symptom | Likely cause |
|---------|--------------|
| Connection refused | Ollama/server not running, wrong `base_url` |
| HTTP 401 | Missing/wrong credential; run `hilo auth status` and check env precedence |
| HTTP 404 | `base_url` missing `/v1` for an OpenAI-compatible server |
| No tool calls | Model does not support tool calling |
| Empty stream | Server does not support streaming or returned no finish reason; Hilo retries transient failures (check `--trace`) |
| Stream idle or timed out | Raise the endpoint's `timeout_secs`; streaming uses it as connect/header and per-chunk idle timeout |
| Empty summary or length stop on reasoning model | Raise endpoint `max_tokens` and `[runtime].compaction_max_tokens` |
| No reasoning output | Model/server has no reasoning channel, or `thinking` is off |
| Google login says client credentials required | Set `HILO_GOOGLE_CLIENT_ID` and `HILO_GOOGLE_CLIENT_SECRET` |
| Google refresh asks to sign in again | Refresh token revoked/expired; run `/login google` |
| Copilot model list empty or missing tools | Account policy disabled model or model lacks tool-call capability |

Provider adapters share the same request/stream model, so adding a new protocol
means implementing one trait, not touching the agent loop. Auth resolution and
refresh flows are isolated in `src/auth/`; see
[ADR 0009](../adr/0009-provider-auth.md).
