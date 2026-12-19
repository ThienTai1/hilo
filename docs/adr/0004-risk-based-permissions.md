# ADR 0004: Central risk-based permission layer

## Status
Accepted

## Context
Hilo runs with the user's OS permissions. Reads and repo-scoped edits are
routine, while shell commands and destructive operations need supervision. If
each tool implemented its own checks, policy would drift and be hard to audit.

## Decision
Centralise approval in `src/permission/`. Tools declare a coarse `Risk`
(`ReadOnly`, `RepositoryWrite`, `Shell`, `Destructive`) based on their arguments.
The permission layer maps risk to `Allow`, `Ask`, or `Deny` using configuration.
The agent consults it before every execution and asks the UI when required.
Denials become structured tool results so the model can recover.

## Alternatives
- Per-tool checks: rejected for inconsistency and audit difficulty.
- Always ask: rejected as too noisy for routine reads/writes.
- OS sandbox now: deferred; it is a separate, larger design decision.

## Consequences
- Policy is one place to inspect and test.
- `bash` is not sandboxed; documentation says so explicitly.
- `AlwaysAllow` is a session-scoped grant per tool + risk. It is held in Agent
  Core, never in the UI, and never overrides a policy `Deny`.
- Finer command/path classification and persisted approvals remain future work.
