# ADR 0005: Separate context builder from the agent loop

## Status
Accepted

## Context
Context will evolve: project instructions now, then retrieval, compaction,
skills, and task context. If the agent loop constructs provider messages inline,
each of those changes touches orchestration.

## Decision
Make `ContextBuilder` responsible for converting persisted session entries plus
system/project instructions into provider messages. The agent loop asks it for
messages before each request and never performs persistence-to-provider mapping
itself.

## Alternatives
- Build messages inside the agent loop: rejected; couples orchestration to
  context policy.
- Persist provider-ready messages directly: rejected; couples storage to a
  provider and blocks future context transformations.

## Consequences
- Context selection can change without editing the loop.
- Context assembly is unit-testable in isolation.
- The session format stays provider-independent.
