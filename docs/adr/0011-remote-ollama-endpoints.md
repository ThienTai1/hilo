# ADR 0011: Remote Ollama endpoints on other devices

## Status

Accepted.

## Context

Hilo users may run inference on a more capable machine on the same LAN, VPN, or
private network instead of running Ollama locally. The product requirements
explicitly allow model inference on another device while keeping Hilo execution,
configuration, and sessions local to the primary machine. The provider already
speaks Ollama's `/api/chat`, `/api/tags`, and `/api/show` protocol, but remote
use needs clear configuration, URL handling, and an option for proxies that
require authentication.

## Decision

- Remote Ollama servers are ordinary named `[[endpoints]]` entries with
  `provider = "ollama"` and a reachable `base_url`. Multiple remote servers may
  coexist with local Ollama, and selection remains manual (`--endpoint`,
  `/model <endpoint>`).
- Endpoint URLs are normalized and validated at startup and when saved from the
  TUI. Empty URLs receive the provider default, trailing slashes are removed,
  bare Ollama `host`, `host:port`, IPv4, and IPv6 values become
  `http://host:11434` or `http://host:port`, and only `http`/`https` URLs with
  a host and no embedded credentials/query/fragment are accepted. Endpoint
  names must be unique.
- The TUI `/settings` screen exposes the active endpoint's `base_url` as an
  editable server URL / IP text field. Saving validates the edited snapshot,
  atomically persists the config, rebuilds the provider registry, and reports
  errors in the modal without modifying the file.
- Ollama's `/api/*` protocol is identical for local and remote servers. IPv4,
  hostnames, and IPv6 literals work without provider-specific configuration.
- An endpoint may set `api_key_env` naming an environment variable. For Ollama,
  its non-empty value is sent as `Authorization: Bearer <token>` on chat,
  model-list, and `/api/show` requests. A configured but missing/empty variable
  fails with an authentication error before any request is sent. Unauthenticated
  Ollama leaves `api_key_env` unset.
- Hilo does not discover servers, modify remote server settings, route
  automatically, or synchronize sessions/configuration across devices. Binding
  Ollama to a reachable interface and firewalling the port remain the operator's
  responsibility.

## Consequences

- Connecting to another device requires only a reachable URL and optional token
  reference in local config, or the endpoint's server URL / IP can be entered
  directly through the TUI settings screen.
- LAN IPs, hostnames, IPv6, and HTTPS reverse proxies are all supported through
  one configuration field.
- Validation catches malformed remote URLs and duplicate endpoint names early.
- Ollama has no built-in authentication; docs must warn users to expose it only
  on trusted networks or behind an authenticating TLS proxy.
