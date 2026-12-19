# ADR 0001: Rust modular monolith, no agent framework

## Status
Accepted

## Context
Hilo is both a practical personal tool and a learning project. An agent framework
would hide the provider, loop, tool, and session mechanics that the project
exists to explore. A distributed or plugin-first architecture would add
operational complexity before the core is reliable.

## Decision
Build Hilo as a Rust modular monolith using plain application code and explicit
internal interfaces. No agent framework. One binary, in-process components.

## Alternatives
- Use an existing agent framework: rejected for opacity and dependency weight.
- Microservices or a plugin runtime: rejected as premature.
- A scripted language runtime: rejected for MVP.

## Consequences
- The loop, provider adapters, and tools are directly readable and testable.
- We own orchestration, streaming assembly, and error handling.
- Extensibility must be designed deliberately through traits and registries.
