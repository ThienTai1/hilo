# Plan: Hilo ↔ oMLX context configuration (Qwen4-35B-A3B, large-context OK)

Goal: one correct, easy-to-change number per knob so Hilo and oMLX agree on
the context budget, and Hilo's window is capped by **config only** — no
changes to provider detection, agent loop, or TUI.

> Revision 2 — supersedes the 256K "reality check": with oMLX + Splash the
> model occupies only ~7.8 GB at load and ~8+ GB even past 500K context, so a
> large window is viable on this 24 GB machine. The old 65536 recommendation
> was just mirroring a stale local oMLX cap, not a hardware limit.

## How the knobs actually work (verified in code)

### Hilo side

| Knob | Location | Effect |
|---|---|---|
| `endpoints[].context_window` | `config.toml` (per endpoint) | The *only* input to auto-compaction (`Agent::with_context_window`, `should_auto_compact` at 90% of window) and the TUI usage display. `None` ⇒ compaction never fires. |
| `endpoints[].max_tokens` | `config.toml` (per endpoint) | Per-request **output** cap. Sent as `max_tokens` in every OpenAI request body (`provider/openai.rs`), overriding oMLX's global default. |
| `runtime.compaction_max_tokens` | `config.toml` (default 8192) | Output budget for the compaction *summary* call; retry uses `max(this, endpoint.max_tokens)`. |

Resolution order for the window (`App::context_window`, `app/settings.rs:40`):
**explicit `context_window` config wins**; otherwise the provider's
`context_window()` is queried. For an openai-provider endpoint that returns
`None` (only the ollama adapter implements it) — so with `context_window`
unset on the oMLX endpoint, auto-compaction is silently disabled. Explicit
config is therefore not just convenient, it is required today.

### oMLX side (`~/.omlx/settings.json` → `sampling`)

- `max_context_window` — **server-side prompt cap** (rejects longer prompts).
  Currently 65536 locally; raise this if Hilo will send bigger prompts.
- `max_tokens` — server default output cap, applies only when a request omits
  `max_tokens`. Hilo always sends it, so this value is irrelevant to Hilo.
- `/v1/models` `max_model_len` reports the architecture length (1048576 here),
  ignoring the server cap — upstream jundot/omlx#1308 (over-correction of
  #2473, closed not-planned). **Never auto-trust it; set Hilo's window
  explicitly.**

### The matching rule

```
Hilo context_window  ≤  oMLX sampling.max_context_window   (prompt cap)
Hilo max_tokens      ≤  oMLX sampling.max_tokens           (output default; moot — Hilo sends its own)
```

Mismatch failure modes:

- **Hilo window > oMLX cap** → Hilo compacts at 90% of a window oMLX rejects
  long before; requests error with a prompt-too-long. Compaction becomes
  useless. (This was the state at 262144 vs 65536.)
- **Hilo window < oMLX cap** → safe but conservative; Hilo compacts early.
- **Both unset/None in Hilo** → no compaction, hard errors at the oMLX cap.
- **Hilo max_tokens > window** → a single reply could outgrow the remaining
  context; keep `max_tokens ≤ ~1/3 of window` so one long answer plus history
  still fits.

## Easy configuration (what to do)

Everything below is per-endpoint config in `~/.config/hilo/config.toml` —
zero code changes, and it cannot affect other providers because
`context_window`/`max_tokens` live on `EndpointConfig` and are consumed only
by the agent-loop window input and the per-endpoint provider constructor.

```toml
[[endpoints]]
name = "omlx"
provider = "openai"
base_url = "http://127.0.0.1:8000/v1"
model = "Qwen4-35B-A3B-UD-Q4_K_M"
api_key_env = "OMLX_API_KEY"
# Prompt budget Hilo manages. Keep ≤ oMLX sampling.max_context_window.
context_window = 262144   # 256K (chosen); adjust freely — see rule above
# Per-request output cap Hilo sends to oMLX (oMLX default would also be 32768).
max_tokens = 32768
```

Auth — one-time, no env var needed in every shell:

```bash
hilo auth login openai   # paste the sk-omlx-... key from ~/.omlx/settings.json
```

The openai provider resolves credentials as: `api_key_env` → provider env
(`OPENAI_API_KEY`) → `~/.config/hilo/auth.json` (`auth login openai`). Store
the oMLX key there once; then `api_key_env` can be left unset entirely.
(If you'd rather keep oMLX's key out of the generic "openai" slot, keep
`api_key_env = "OMLX_API_KEY"` and export it in your shell profile.)

Keep oMLX's cap in sync when you change the Hilo window:

```bash
# raise oMLX prompt cap to 256K (edit ~/.omlx/settings.json):
#   "sampling": { "max_context_window": 262144, ... }
omlx restart
```

Optionally also align oMLX's output default so both files tell the same
story (Hilo ignores it, but a human reading the config shouldn't be confused):
`"sampling": { "max_tokens": 32768 }` — already 32768 locally.

## Verification

1. `hilo` starts; endpoint list shows `omlx`.
2. Run a turn; TUI header/sidebar shows usage against the configured window
   (256K) — `state.sync_context_window` reads the endpoint config, and
   `spawn_context_lookup` calls `App::context_window`, which short-circuits on
   the explicit value without contacting the server.
3. Auto-compaction sanity: after a long session, usage crosses 90% of the
   window and a `Note` compaction entry is appended (append-only; older
   entries stay on disk).
4. Negative test (mismatch demo, optional): set Hilo window above the oMLX
   cap and confirm oMLX errors at the cap — documents why the rule exists.

## Optional code improvements (small, optional, provider-scoped)

- **openai adapter `context_window()` fallback**: implement `Provider::
  context_window()` reading `max_model_len` from `/v1/models`. Cheap, but
  given jundot/omlx#1308/#2473 it would return the bogus 1M — so this only
  helps well-behaved servers. Explicit config stays the reliable path; the
  fallback should stay strictly below any explicit value (it already is, by
  resolution order).
- **Config validation warning**: at `Config::validate`, if
  `context_window.is_none()` for a non-ollama endpoint, log a one-line hint
  that auto-compaction is disabled — turns the silent failure mode into a
  discoverable one. Pure diagnostics; no behaviour change.
- Neither touches the agent loop or branches on provider kind; both stay in
  `provider/openai.rs` and `config.rs` respectively.

## Current machine state (checked 2026-02)

- oMLX up on `127.0.0.1:8000`; `sampling.max_context_window = 65536`,
  `sampling.max_tokens = 32768`; `/v1/models` reports `max_model_len = 1048576`
  (bogus, ignore).
- `~/.config/hilo/config.toml` does not exist yet; `auth.json` is empty `{}`.
- **Decisions (rev 2)**: target window **256K**; API key stored in Hilo's
  credential file (`~/.config/hilo/auth.json`, written by `hilo auth login
  openai` or hand-edited) — no env var. Config file not written yet; this
  plan is documentation only for now.
- To go live: raise oMLX `sampling.max_context_window` 65536 → 262144,
  `omlx restart`, store the key, then create the config above.

## Risks

- Raising oMLX `max_context_window` far beyond what you actually use costs
  nothing by itself (KV cache grows on demand), but a very large Hilo window
  delays compaction — very long sessions mean slower prefill and more cache
  pressure. Tune the window to your typical session, not the model's max.
- Splash/GDN models may have engine-level ceilings below the advertised
  architecture length; if a request at high usage fails inside oMLX, lower
  the Hilo window (and the oMLX cap together) until it passes.
- `hilo auth login openai` stores the key under the "openai" provider id; if
  you ever add a real OpenAI endpoint, re-login to separate them (or use the
  `api_key_env` route).
