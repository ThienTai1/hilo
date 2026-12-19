# ADR 0009: Pi-style provider authentication and subscription adapters

## Status
Accepted

## Context
Hilo originally supported only Ollama and API-key OpenAI-compatible endpoints,
with `api_key_env` on each endpoint. That left no way to use subscription plans
(Claude Pro/Max, ChatGPT Plus/Pro, Google AI Ultra, GitHub Copilot) or to log in
interactively, and new protocols (Anthropic Messages, Codex Responses, Google
Generative Language) need different auth headers, base URLs, and streaming
shapes.

Constraints from this repository:

- Rust only; no runtime bridge or agent framework.
- Provider-specific protocol/auth logic stays in `src/provider/`; the agent loop
  never branches on provider kind.
- CLI and TUI are presentation-only; login prompts must not require a terminal
  type in shareable code.
- Tests must not call live model or OAuth endpoints.
- Secrets must never be logged.

## Decision
Add a dedicated auth module (`src/auth/`) and Pi-style provider login/logout.

### Credential storage and resolution
- Credentials are stored in a Pi-compatible JSON file at
  `~/.config/hilo/auth.json` (override with `HILO_AUTH_FILE`), written
  atomically with mode `0600` on Unix. No OS keychain is used.
- Entries are keyed by provider ID (`anthropic`, `openai`, `openai-codex`,
  `google`, `github-copilot`, `openrouter`) with Pi aliases (`claude`,
  `codex`/`chatgpt`, `gemini`, `copilot`). Both API-key and OAuth entries are
  supported, and unknown extra fields are preserved across rewrites (for example
  Google DPoP material or Copilot account metadata).
- Request auth resolves in order: explicit endpoint `api_key_env` -> provider
  default environment variables -> stored credential. Environment variables
  therefore remain a supported override for CI and existing setups.
- A single `AuthManager` owns the store and a process-wide refresh lock. Provider
  adapters resolve auth per request so refreshed tokens and dynamic base URLs
  (GitHub Copilot) always apply. OAuth tokens refresh when within five minutes
  of expiry.

### Login flows and protocol adapters
- `src/auth/interaction.rs` defines UI-agnostic prompts/events
  (`AuthInteraction`); CLI and TUI implement it, including modal text/secret/
  select prompts in the TUI and browser/device-code flows.
- OAuth flows implement PKCE with loopback callbacks and manual/device-code
  fallbacks: Anthropic Claude Pro/Max (Claude Code identity system block, beta
  headers, canonical tool-name mapping), OpenAI Codex/ChatGPT (Responses API,
  developer system items, encrypted reasoning include), Google AI Ultra (DPoP
  ES256 proofs with nonce/server-time retry, ID-token validation, env-supplied
  Desktop client credentials), GitHub Copilot (device flow + token exchange),
  and OpenRouter (PKCE code exchange for a permanent key).
- New `ProviderKind` variants and adapters cover Anthropic Messages, OpenAI
  Codex Responses, Google Gemini, and GitHub Copilot. Copilot Claude models are
  routed to the Anthropic Messages adapter; other Copilot models use the
  OpenAI-compatible adapter. Model listing (`Provider::list_models`) feeds the
  TUI `/model` picker for every provider.
- The agent loop stays provider-agnostic; adapters expose only the shared
  `Provider` trait and stream events.

### Surfaces
- CLI: `hilo auth login [provider] [--api-key] [--no-browser]`,
  `hilo auth logout [provider]`, `hilo auth status [provider]`, plus `/login`
  and `/logout` inside the interactive CLI.
- TUI: `/login [provider]` and `/logout [provider]` use async auth tasks and
  channel UI events, and refresh the active endpoint's model list after a
  successful login for the matching provider.

## Alternatives
- **OS keychain (Keychain/libsecret/DPAPI)**: rejected for now. It adds
  platform-specific dependencies and native surfaces, and Pi compatibility
  (`auth.json`) makes credentials inspectable and portable. The file mode is a
  deliberate trade-off; a keychain backend can be added behind `AuthStore`.
- **Inline keys in `config.toml`**: rejected; keeps secrets out of a file users
  share and lets one credential serve multiple endpoints and dynamic refresh.
- **Delegate login to provider CLIs**: rejected; it couples Hilo to external
  tools and their file formats, and many providers require custom OAuth clients
  (for example Google AI Ultra and Claude Code headers).
- **Refresh tokens inside each adapter**: rejected; concurrent turns would race
  on rotating refresh tokens. A shared manager with a lock gives one refresh
  path, and adapters stay focused on wire formats.
- **Treat Claude/Copilot as plain OpenAI-compatible endpoints**: rejected; they
  need protocol-specific headers, request shapes, and streaming events.

## Consequences
- Users can log in interactively and use subscription plans or API keys without
  editing config; environment variables still win for overrides.
- `auth.json` is plain text on disk, protected by `0600` permissions rather than
  OS isolation; users must protect their config directory. Secrets are never
  logged.
- Adding providers now touches `ProviderKind`, `provider::build_provider_with_auth`,
  and (for login) `auth::PROVIDERS`/`flows`; docs and mock-server tests must
  cover new wire formats and refresh paths.
- Anthropic OAuth relies on Claude Code-compatible identity headers/tool names
  and may need updates if Anthropic changes its OAuth requirements. Google AI
  Ultra depends on env-supplied OAuth client credentials.
- Copilot non-Claude models currently use `/chat/completions`; Responses-only
  Copilot models may need a dedicated routing path later.
