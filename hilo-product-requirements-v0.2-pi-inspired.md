# Hilo --- Product Requirements & Technical Requirements

> **Document status:** Revised discovery baseline\
> **Version:** 0.2\
> **Last updated:** 2026-12-08\
> **Product:** Hilo --- Personal AI Coding Agent\
> **Primary language:** Rust\
> **Initial interface:** CLI\
> **Design inspiration:** Pi Coding Agent (pi.dev)\
> **Target user:** Personal use

------------------------------------------------------------------------

## 1. Product Overview

### 1.1 Product vision

Hilo is a personal, extensible AI coding agent that runs in the
terminal. It helps the user understand, explore, modify, test, and
maintain a codebase through a model-driven agent loop and a small set of
reliable tools.

Hilo is inspired by the architecture and product philosophy of Pi Coding
Agent: keep the agent core focused, make the runtime understandable, and
provide deliberate extension points rather than placing every possible
workflow in the core.

Hilo is an independent Rust implementation. It must not depend on Pi's
TypeScript packages, copy Pi's implementation verbatim, or use an agent
framework.

Hilo is both: - A practical coding assistant for daily personal
development. - A learning project for understanding LLM providers, agent
loops, tools, sessions, context assembly, and extensibility.

### 1.2 Product priorities

-   **70% product usefulness:** build a reliable tool that is genuinely
    useful for coding.
-   **30% learning:** keep the implementation understandable and use it
    to learn Rust and agent architecture.

### 1.3 Product principles

1.  Build with Rust and plain application code; no agent framework.
2.  Keep the core small, modular, readable, and debuggable.
3.  The Agent Core must be independent from the CLI presentation layer.
4.  Use a straightforward agent loop as the central execution model.
5.  Treat tools as explicit capabilities with schemas and isolated
    execution logic.
6.  Make sessions persistent and design their representation so
    branching can be added without rewriting the agent.
7.  Build context from the active conversation, project instructions,
    and relevant resources; do not dump the entire repository into every
    request.
8.  Prefer the least powerful customization mechanism that solves the
    need.
9.  Keep risky operations subject to Hilo's approval policy.
10. Add advanced features only after the basic single-agent experience
    is reliable.

------------------------------------------------------------------------

## 2. Product Scope

### 2.1 Core capabilities

Hilo should provide the following capabilities through its agent and
tools:

1.  **Repository exploration** --- inspect directory structure and
    locate files.
2.  **Code understanding** --- explain code, dependencies, and
    architecture.
3.  **File reading and search** --- retrieve relevant source and text on
    demand.
4.  **Code generation** --- create new files and code.
5.  **Code editing** --- make bounded changes to existing files.
6.  **Command execution** --- run shell commands under the configured
    permission policy.
7.  **Testing and debugging** --- run tests, inspect failures, and help
    fix defects.
8.  **Git awareness** --- inspect status and diffs; additional Git
    workflows can be added later.
9.  **Project instructions** --- load durable repository-specific
    guidance.
10. **Customization** --- add reusable instructions, skills, prompt
    templates, and eventually executable extensions.

### 2.2 Initial scope boundaries

-   One active repository / working directory per session.
-   One Hilo process runs on a primary machine.
-   LLM inference may be provided by local or remote endpoints,
    including Ollama-compatible servers on other devices.
-   Each Hilo installation has its own local configuration and
    application data.
-   No central Hilo server or automatic cross-machine synchronization is
    required.
-   CLI first; a richer TUI is a later interface option.
-   One primary agent per session in the initial implementation.
-   The initial product does not require subagents, task graphs, or
    distributed execution.

### 2.3 Explicitly out of initial scope

-   Agent teams, dynamic subagents, and specialist-agent orchestration.
-   Dependency-aware multi-agent task scheduling.
-   Git worktree isolation for parallel agents.
-   A complex planner/task-management subsystem.
-   Arbitrary third-party executable extensions in the first MVP.
-   Full resumable tool execution after process interruption.
-   A full-screen TUI.
-   Sophisticated automatic model routing or load balancing.
-   Automatic synchronization of sessions/configuration between
    machines.

These are not necessarily rejected forever. They require separate
justification and design before being added.

------------------------------------------------------------------------

## 3. Pi-Inspired Design: What Hilo Adopts and What It Does Not

This section distinguishes Pi's documented design from Hilo's own
decisions.

### 3.1 Concepts to learn from Pi

Pi's documented runtime coordinates: - Model requests and streaming
responses. - Tool definitions and tool execution. - Context assembly for
each model request. - Persistent session history. - Compaction when the
conversation becomes too large. - Extension and resource discovery.

Pi's agent loop can be understood as:

1.  Add the user message to the active session.
2.  Build a model request from system instructions, conversation
    history, available tools, and model settings.
3.  Send the request through the selected provider.
4.  Stream and record the assistant response.
5.  If the response contains tool calls, validate and execute them.
6.  Record tool results in the session.
7.  Continue with another model request when the run requires it.
8.  Finish when the assistant completes the turn without further tool
    work.

Pi also uses a tree-shaped session history. The active branch supplies
the conversation sent to the model. Compaction adds a summary to the
persisted history and reduces the context sent in later requests without
deleting the original session entries.

Pi extensions can register tools, commands, providers, and event
handlers. Skills provide task-specific instructions and supporting files
that are loaded when relevant.

### 3.2 Hilo's implementation choices

Hilo adopts the architectural concepts, not Pi's implementation language
or exact internal APIs.

  -----------------------------------------------------------------------
  Area                                Hilo direction
  ----------------------------------- -----------------------------------
  Agent loop                          Adopt as the central runtime
                                      abstraction

  Provider layer                      Rust interfaces and provider
                                      adapters

  Tools                               Built-in tools first; explicit
                                      registry and schemas

  Sessions                            Persistent event/message history;
                                      design for branch support

  Context                             Assemble from system instructions,
                                      session, project files, and tools

  Compaction                          Later, after reliable session
                                      persistence

  Skills                              Support file-based reusable
                                      instructions after MVP

  Extensions                          Design extension points early;
                                      implement executable extensions
                                      later

  CLI                                 Keep UI as a client of the Agent
                                      Core

  Permissions                         Hilo-specific risk-based approval
                                      policy
  -----------------------------------------------------------------------

### 3.3 Important differences

-   Pi is implemented in TypeScript; Hilo is implemented in Rust.
-   Pi's extension modules run inside the Pi process. Hilo must not
    assume it can or should load TypeScript modules.
-   Hilo's initial extension mechanism should be conservative. A tool
    registry and stable Rust interfaces are sufficient for the first
    stage. A safe external extension mechanism is a later design
    decision.
-   Hilo retains a risk-based approval layer as a product requirement.
    This is a Hilo decision, not a claim that Pi uses the same approval
    model.
-   Hilo initially targets a simpler single-agent coding workflow.
    Multi-agent orchestration is not part of the core design.

------------------------------------------------------------------------

## 4. Confirmed Product Decisions

  -----------------------------------------------------------------------
  ID                      Area                    Decision
  ----------------------- ----------------------- -----------------------
  D-01                    Product type            Pi-inspired, extensible
                                                  terminal coding agent

  D-02                    Implementation          Rust, plain application
                                                  code, no agent
                                                  framework

  D-03                    Project scope           One repository /
                                                  working directory per
                                                  session

  D-04                    Product/learning        70% product usefulness,
                          priority                30% learning

  D-05                    Core execution          Single-agent loop first

  D-06                    Autonomy                Supervised agent

  D-07                    Approval policy         Risk-based approval for
                                                  configured sensitive
                                                  actions

  D-08                    Interaction             Chat-first CLI with
                                                  visible tool activity

  D-09                    Context foundation      Project-aware context

  D-10                    Tool system             Built-in tools plus a
                                                  planned extension path

  D-11                    LLM connectivity        OpenAI API and
                                                  Ollama-compatible
                                                  endpoints initially

  D-12                    Endpoint configuration  Multiple locally
                                                  configured endpoints

  D-13                    Endpoint selection      Manual selection first;
                                                  basic automatic
                                                  selection may follow

  D-14                    Session storage         Persistent local
                                                  sessions; exact
                                                  format/schema to be
                                                  finalized

  D-15                    Configuration           Local configuration per
                                                  installation

  D-16                    User interface          CLI first; TUI may
                                                  follow

  D-17                    Testing                 Progressive unit and
                                                  integration testing

  D-18                    Observability           Structured logs and
                                                  tracing

  D-19                    Documentation           Progressive
                                                  documentation and ADRs

  D-20                    Extensibility           Prefer small composable
                                                  mechanisms:
                                                  instructions, skills,
                                                  tools, extensions
  -----------------------------------------------------------------------

### 4.1 Decisions superseded from version 0.1

The following version 0.1 decisions are no longer baseline requirements:

-   OpenCode-like product direction.
-   Main Agent plus dynamically created subagents as the normal
    architecture.
-   General-purpose subagent lifecycle and subagent context isolation.
-   Dependency-aware task scheduling.
-   Git worktree isolation for parallel modifying agents.
-   A task graph as a required MVP subsystem.
-   Automatic endpoint routing as a required MVP capability.

The earlier advanced context roadmap is retained in Section 10.

------------------------------------------------------------------------

## 5. Primary User Workflow

### 5.1 Initial interactive workflow

1.  The user opens a terminal in a repository and starts Hilo.
2.  Hilo resolves the working directory and loads local settings and
    trusted project instructions.
3.  The user selects or uses the configured model/provider.
4.  The user enters a request in the interactive CLI.
5.  Hilo builds the model context from the system prompt, session
    history, project instructions, and available tool definitions.
6.  Hilo sends the request and streams the response.
7.  If the model requests tools, Hilo validates the tool calls and
    applies the permission policy.
8.  Hilo executes permitted tools and records their results.
9.  Hilo sends tool results back to the model and continues the loop.
10. Hilo displays the final response and leaves the session available
    for continuation.

### 5.2 Expected interaction

The user should be able to: - Ask questions about the current
repository. - Ask Hilo to inspect or change code. - See which tools are
being called and their outcomes. - Approve or reject operations that
require approval. - Interrupt a running operation. - Continue a previous
session. - Start a new session. - Change the selected model/provider
when supported.

Plans may be produced naturally by the model when useful, but a
mandatory task graph is not required.

------------------------------------------------------------------------

## 6. Functional Requirements

Priority labels: - **MVP:** required for the first useful version. -
**Later:** planned after the core is stable. - **TBD:** requires a
separate design decision.

### FR-01 --- Interactive CLI

Hilo shall provide an interactive terminal session.

It shall support: - Starting in the current working directory. -
Accepting user messages. - Streaming assistant output where supported. -
Displaying tool calls, progress, and results. - Handling Ctrl+C /
cancellation safely. - Exiting cleanly. - Useful command-line flags for
model, provider, session, and non-interactive operation as the design
matures.

**Priority:** MVP

### FR-02 --- Agent loop

Hilo shall implement its own agent loop without an agent framework.

The loop shall: - Accept user messages. - Build a model request from the
current context and active tool definitions. - Call the selected LLM
provider. - Handle streamed assistant events. - Detect assistant tool
calls. - Validate tool names and arguments. - Execute authorized
tools. - Append tool results to the conversation/session. - Continue
model interaction when tool results require another response. - Stop
when the assistant turn is complete, an error occurs, or the run is
cancelled.

The loop must have explicit limits for maximum tool iterations / run
duration to prevent runaway execution.

**Priority:** MVP

### FR-03 --- LLM provider interface

Hilo shall define a provider-independent interface for model requests
and streaming responses.

Initial provider compatibility: - OpenAI API. - Ollama-compatible API
endpoints.

The provider layer shall account for differences in: - Streaming event
formats. - Tool-call formats. - Model metadata and context limits. -
Authentication. - Error responses and timeouts.

Do not assume that all endpoints support identical capabilities.

**Priority:** MVP

### FR-04 --- Model and endpoint configuration

Hilo shall allow the user to configure multiple model endpoints locally.

An endpoint configuration may contain: - Unique endpoint name. -
Provider/protocol type. - Base URL. - Model identifier. - Credential
reference or environment variable. - Request timeout. - Optional
capability declarations.

Initial behavior: - The user can select a configured endpoint/model. - A
sensible default can be configured. - Automatic routing is not required
for the first MVP. - Multiple Ollama servers may be configured as named
endpoints, each with a reachable `base_url` pointing at a local or
remote device (for example `http://192.168.1.50:11434`,
`http://gpu-box.local:11434`, or an HTTPS reverse proxy). - An Ollama
endpoint may optionally reference an environment variable containing a
bearer token (`api_key_env`) for servers protected by a reverse proxy.
- Endpoint URLs are validated and normalized at startup; a bare Ollama
IP/hostname/`host:port` is treated as `http://host:11434` (or the explicit
port). - The TUI settings screen can edit the active endpoint's server
URL / IP and persist it to the config file, with validation errors shown
before saving. - Switching between configured endpoints updates only the
current session.

Hilo runs on one primary machine; inference may occur on another
machine. This is remote model inference, not distributed execution of
Hilo. Automatic discovery of Ollama servers, automatic routing/load
balancing, and cross-machine session/configuration sync are not part
of the initial scope. Remote Ollama servers must be reachable from the
primary machine and should be restricted to trusted networks (or
protected by TLS/authentication) because Ollama itself has no built-in
user authentication.

**Priority:** MVP for configuration and manual selection; automatic
routing later.

### FR-05 --- Tool registry and tool definitions

Hilo shall represent tools as explicit capabilities.

Each tool definition shall include: - Stable tool name. - Description
for the model. - Input schema. - Execution implementation. - Optional
metadata such as permission/risk category.

Tool definitions sent to the model shall be generated from the active
tool registry.

Tool execution shall be separate from model/provider request code.

The registry should support registering built-in tools now and custom
tools later.

**Priority:** MVP

### FR-06 --- Built-in coding tools

The first useful tool set should include:

  Tool           Purpose
  -------------- ---------------------------------------------------
  `read`         Read a file or a bounded range
  `write`        Create or overwrite a file within allowed scope
  `edit`         Apply a bounded edit to an existing file
  `bash`         Execute a shell command under the approval policy
  `web_search`   Search the public web for relevant pages
  `web_fetch`    Fetch an HTTP(S) URL and extract its content

Tool schemas must be clear and validated before execution. File tools
must enforce repository scope and reasonable size limits. Web tools must
accept only HTTP(S) URLs, bound response sizes, and enforce timeouts.

**Priority:** MVP, staged by tool.

### FR-07 --- Tool execution and error handling

Tool execution shall: - Validate arguments against the tool schema. -
Return structured success or error results. - Preserve tool-call IDs so
results match the originating call. - Enforce timeouts and output
limits. - Capture exit status for shell commands. - Avoid crashing the
entire application because one tool fails. - Record tool calls and
results in session history.

A tool error should normally be returned to the model as a tool result
so the agent can recover, unless the error is fatal or the user cancels
execution.

**Priority:** MVP

### FR-08 --- Risk-based approval

Hilo shall use a supervised execution model.

Initial direction:

  Action                                    Initial policy
  ----------------------------------------- ---------------------------------
  Read files within repository              Automatic
  Search repository                         Automatic
  Inspect Git status/diff                   Automatic
  Create/edit files within allowed scope    Automatic
  Run ordinary project tests                Automatic or configurable
  Run potentially risky shell commands      Ask approval
  Delete files                              Ask approval
  Git commit or destructive Git operation   Ask approval
  Access paths outside repository           Ask approval or deny by default

The policy shall be centralized rather than reimplemented independently
by each tool.

The exact command classification, path rules, and approval persistence
behavior remain TBD.

**Priority:** MVP foundation

### FR-09 --- Session persistence

Hilo shall persist conversations locally.

A session should preserve enough information to reconstruct the model
conversation, including: - User messages. - Assistant messages. -
Assistant tool calls. - Tool results. - Relevant model/provider
changes. - Session metadata and timestamps.

The storage design should support future session continuation and
branching.

Initial implementation may use a simple linear session. The data model
should avoid assumptions that make a future tree of entries impossible.

Original session history should not be destructively rewritten merely
because a shorter context is sent to the model.

**Priority:** MVP for basic persistence; branching later.

### FR-10 --- Session lifecycle

Hilo should support: - New session. - Continue most recent session for
the current project. - Resume/select a previous session. - List
sessions. - Rename or label a session where useful. - Export a session
later.

Session behavior and CLI command syntax remain TBD.

**Priority:** Basic new/continue MVP; session picker and advanced
lifecycle later.

### FR-11 --- Context assembly

Before each model request, Hilo shall assemble context from: - Base
system instructions. - Current session history. - Project-level
instructions/context files. - Active tool definitions and tool
guidance. - Any explicitly attached user content.

Hilo shall not send the entire repository by default. Relevant files
should be read and included on demand through tools or retrieval.

The context builder shall be a distinct component so context selection
can evolve independently from the agent loop.

**Priority:** MVP foundation

### FR-12 --- Project instructions and resources

Hilo should support project-level instruction files, initially with a
simple documented convention such as `AGENTS.md` or a Hilo-specific
file.

It should also reserve a project-local configuration/resource directory
for future: - Project settings. - Skills. - Prompt templates. -
Extensions.

Do not load executable project resources without an explicit trust
policy. The exact discovery rules and supported filenames remain TBD.

**Priority:** Basic project instructions later in MVP; resource
discovery later.

### FR-13 --- Context compaction

When session history approaches the model context limit, Hilo should
eventually: - Estimate or obtain context usage where available. - Select
an appropriate older history range. - Summarize information needed to
continue. - Preserve recent messages. - Persist the summary as a session
event/entry. - Rebuild the next model context from the summary and
retained messages.

Compaction must not delete original history.

Manual compaction may be added alongside automatic compaction.

**Priority:** Later, but session format should anticipate it.

### FR-14 --- Extensibility

Hilo shall be designed for extension without making arbitrary executable
plugins an MVP requirement.

Potential extension mechanisms, in increasing power: 1. Project/user
instruction files. 2. Prompt templates. 3. Skills: directories
containing instructions and optional reference files/scripts. 4. Custom
tool registration through a defined interface. 5. Executable extensions
with lifecycle hooks and richer APIs.

The initial implementation should establish clear internal interfaces
for tools, providers, context contributions, and CLI commands.

The external extension language/runtime, packaging, trust model,
versioning, and compatibility contract remain TBD.

**Priority:** Internal extension points MVP; user-facing extension
system later.

### FR-15 --- Observability

Hilo shall emit structured logs and tracing events.

Useful fields include: - `session_id` - `message_id` - `run_id` -
`provider_id` - `model_id` - `tool_call_id` - `tool_name` -
`duration_ms` - `status` - `error_code`

Do not log API keys, authorization headers, or full source content by
default.

**Priority:** MVP foundation

### FR-16 --- Documentation

Maintain: - README. - Architecture overview. - Installation and
configuration guide. - Provider setup guide. - Tool behavior and
permission guide. - Development guide. - ADRs for significant
architecture choices.

**Priority:** MVP

------------------------------------------------------------------------

## 7. Non-functional Requirements

### NFR-01 --- Maintainability

-   Modular Rust code with clear responsibilities.
-   No agent framework.
-   Avoid premature abstraction and unnecessary dependencies.
-   Keep core logic testable independently from the CLI.
-   Keep provider-specific code out of the agent loop.

### NFR-02 --- Reliability

-   Handle network failures, malformed provider responses, and tool
    errors gracefully.
-   Persist session events safely.
-   Avoid losing session history on normal shutdown.
-   Bound tool execution time and output size.
-   Support cancellation without corrupting session state.

### NFR-03 --- Safety

-   Enforce repository scope for file operations.
-   Centralize approval decisions.
-   Never expose credentials in logs or committed configuration.
-   Treat project-provided executable extensions as untrusted until
    explicitly approved.
-   Clearly explain that process-level permissions are not equivalent to
    sandboxing.

### NFR-04 --- Performance

-   Stream model output where supported.
-   Retrieve project files on demand.
-   Avoid sending unnecessary history and repository content.
-   Keep terminal rendering responsive during tool execution.

### NFR-05 --- Portability

-   Build as a Rust application for supported operating systems.
-   Store configuration and sessions locally.
-   Do not require a central server for normal operation.
-   Support remote LLM endpoints over configured network connections.

Supported operating systems and distribution formats remain TBD.

### NFR-06 --- Testability

-   Agent loop tests must run with mocked providers.
-   Tool tests should use temporary directories.
-   Session persistence should have serialization and recovery tests.
-   Provider adapters should have mocked HTTP/streaming tests.
-   Permission rules should have dedicated unit tests.

------------------------------------------------------------------------

## 8. Conceptual Architecture

The architecture should remain a modular monolith. These are conceptual
responsibilities, not a mandate to create a Rust module for every box
immediately.

``` text
CLI
 |
 v
Application / Session Runtime
 |
 +--------------------+
 |                    |
 v                    v
Agent Core         Session Manager
 |                    |
 +------ Context -----+
 |
 v
LLM Client / Provider Adapter
 |
 v
Model Endpoint

Agent Core
 |
 v
Tool Registry
 |
 +--> read / write / edit
 +--> bash
 +--> web_search / web_fetch
 |
 v
Permission / Approval Layer
```

### 8.1 Component responsibilities

  -----------------------------------------------------------------------
  Component                           Responsibility
  ----------------------------------- -----------------------------------
  CLI                                 Input, output, streaming display,
                                      user approvals

  Application runtime                 Starts sessions, wires
                                      dependencies, handles lifecycle

  Agent Core                          Runs the model/tool loop

  Context Builder                     Builds model-ready messages and
                                      tool definitions

  LLM Client                          Provider-independent request
                                      interface

  Provider Adapter                    Handles API and streaming
                                      differences

  Tool Registry                       Stores available tool definitions
                                      and implementations

  Tool Executor                       Validates and executes tool calls

  Permission Layer                    Decides whether an operation is
                                      allowed or needs approval

  Session Manager                     Persists entries and reconstructs
                                      active history

  Config                              Loads and validates local settings

  Resource Loader                     Discovers project instructions and
                                      later skills/extensions
  -----------------------------------------------------------------------

### 8.2 Architecture constraints

-   Agent Core must not depend on terminal rendering.
-   Provider adapters must not contain agent-loop orchestration.
-   Tools must not call the LLM directly.
-   The permission layer must be applied before tool execution.
-   Session persistence must not be coupled to a particular provider.
-   Context assembly must be independently testable.

------------------------------------------------------------------------

## 9. Session and Context Design

### 9.1 Session model

Pi demonstrates a useful model: persisted session entries can form a
tree, and the active branch determines the history used for the next
model request.

Hilo should preserve this as a target design, but implement it
incrementally: - First: append-only, linear session history. - Next:
stable entry IDs and parent references. - Later: active-branch
selection, fork, and tree navigation. - Later: compaction entries and
branch summaries.

A JSONL append-only session file is a candidate because it is
human-inspectable and naturally stores one event per line. SQLite
remains an alternative if indexing/query requirements justify it. The
final storage choice is an ADR decision, not yet locked.

### 9.2 Context construction

The model request should be assembled from separate inputs: 1. System
prompt and global instructions. 2. Project instructions. 3. Active
session history. 4. Tool definitions and tool guidelines. 5. Any
explicitly attached files or user-provided content.

The Context Builder should own the conversion from persisted session
entries to provider-compatible messages.

### 9.3 Explicit future roadmap: Advanced Context Management

**This roadmap item from version 0.1 is retained. It is not dropped.**

The future design should manage three distinct context scopes:

1.  **Conversation Context** --- the ongoing user/agent dialogue.
2.  **Project Context** --- repository structure, technology stack,
    conventions, and durable project knowledge.
3.  **Task Context** --- information gathered and produced for a
    particular coding task.

Planned capabilities: - Selective retrieval of relevant context before
each LLM call. - Summarization when context becomes too large. -
Token-aware context pruning. - Retention of important information across
long-running work. - Controlled context contribution from skills and
extensions.

Initial approach remains Project-aware; advanced context management is a
planned evolution.

------------------------------------------------------------------------

## 10. Provider and Model Architecture

### 10.1 Responsibilities

Keep these responsibilities distinct:

  -----------------------------------------------------------------------
  Component                           Responsibility
  ----------------------------------- -----------------------------------
  Provider interface                  Common request/streaming contract

  Provider adapter                    Converts common requests to
                                      provider-specific APIs

  Endpoint registry                   Stores configured endpoints

  Model configuration                 Model ID and supported capabilities

  Model selector                      Chooses the configured model for a
                                      session/request
  -----------------------------------------------------------------------

A complex router or scheduler is not required initially.

### 10.2 Endpoint configuration

An endpoint may include: - Name/ID. - Provider type or API compatibility
mode. - Base URL. - Model identifier. - Credential environment
variable/reference. - Timeout. - Context-window metadata if known. -
Capability flags such as streaming and tool calling.

### 10.3 Remote inference topology

-   Hilo runs on one primary machine.
-   Ollama may run locally or on other devices; multiple devices can be
    configured as separate named endpoints.
-   Hilo sends requests to configured endpoints over the network using
    their HTTP(S) `base_url`. LAN addresses, hostnames, and IPv6 literals
    are valid; a bare Ollama IP/hostname/`host:port` is normalized to
    `http://host:11434` or `http://host:port`. The TUI `/settings` screen
    exposes the active endpoint's server URL / IP for direct editing and
    writes validated changes to the local config file.
-   Remote Ollama uses the same `/api/chat`, `/api/tags`, and `/api/show`
    protocol as local Ollama. Model listing and manual endpoint/model
    selection work the same way.
-   Optionally, `api_key_env` names an environment variable whose value
    is sent as `Authorization: Bearer <token>` for a remote Ollama server
    behind an authenticating reverse proxy. Standard unauthenticated
    Ollama ignores or does not need this field.
-   Each Hilo installation retains its own local configuration and
    session data; no central server or automatic cross-device discovery,
    routing, or synchronization is required.
-   The Ollama server on the other device must listen on an interface
    reachable from the primary machine, and host firewalls must allow
    the chosen port on the trusted network. Hilo does not change remote
    server settings.
-   This is remote LLM inference, not distributed Hilo execution.

------------------------------------------------------------------------

## 11. Tool and Permission Architecture

### 11.1 Tool contract

A tool should expose: - Name. - Description. - JSON input schema. -
Execution function. - Permission classification. - Structured result.

The model only receives the tools currently enabled for the session.

### 11.2 Execution lifecycle

1.  Receive a tool call from the provider stream.
2.  Resolve the tool by name.
3.  Validate the arguments.
4.  Check repository/path constraints.
5.  Ask the permission layer whether execution is allowed.
6.  If required, request user approval through the CLI.
7.  Execute the tool with timeout and output bounds.
8.  Convert the outcome into a structured tool result.
9.  Persist the call and result.
10. Continue the agent loop.

### 11.3 Shell execution

Shell execution is powerful and must be treated carefully: - Run with
the current user's OS permissions. - Apply timeout and output limits. -
Display the command before execution. - Require approval for commands
classified as risky. - Do not claim that a process is sandboxed unless
an actual sandbox is implemented.

A future sandbox backend may be evaluated independently.

------------------------------------------------------------------------

## 12. Configuration and Local Data

### 12.1 Local-first behavior

-   Each installation stores its own configuration and session data.
-   No central synchronization service is required.
-   Moving Hilo to another machine means installing and configuring that
    copy independently.
-   Remote model endpoints can be shared by configuring their URLs and
    credentials locally.

### 12.2 Configuration format

JSON or TOML may be used for local settings. The final choice should be
made in an ADR.

Configuration should cover: - Default provider and model. - Configured
endpoints. - Credential references. - Tool enablement. - Permission
policy. - Runtime limits. - Session storage location. - Project resource
discovery settings.

### 12.3 Secrets

-   Never commit secrets.
-   Never log API keys or authorization headers.
-   Prefer environment variables or an appropriate local secret store.
-   Do not store raw credentials in project-level configuration.

### 12.4 Candidate local data layout

``` text
~/.config/hilo/
  config.json
  models.json

~/.local/share/hilo/
  sessions/
  logs/
  cache/

<project>/
  AGENTS.md
  .hilo/
    settings.json
    skills/        # future
    prompts/       # future
    extensions/    # future
```

This is a candidate layout. Platform-specific directory conventions and
exact filenames remain to be finalized.

------------------------------------------------------------------------

## 13. Testing Strategy

### 13.1 Unit tests

Prioritize: - Provider request construction. - Streaming event
parsing. - Agent-loop state transitions. - Tool schema validation. -
Tool-call/result correlation. - Permission classification. - Context
assembly. - Session serialization and active-history reconstruction. -
Configuration parsing and validation.

### 13.2 Integration tests

-   LLM client with mocked HTTP responses.
-   Streaming provider responses.
-   Tool execution in temporary directories.
-   File scope enforcement.
-   Shell timeout and output truncation.
-   Session persistence and continuation.
-   CLI interaction with a mocked provider.

Live API tests should be optional and separate from the default test
suite.

------------------------------------------------------------------------

## 14. Logging and Observability

Use structured logs and tracing rather than relying only on free-form
terminal output.

Potential event fields: - `session_id` - `run_id` - `message_id` -
`provider_id` - `model_id` - `tool_call_id` - `tool_name` - `event` -
`status` - `duration_ms` - `error_code`

Track when available: - LLM request latency. - Input/output token
usage. - Tool execution duration. - Provider errors and retries. -
Session persistence errors. - Context size estimates.

Never log secrets. Avoid logging full prompts, source files, or
sensitive user data by default.

------------------------------------------------------------------------

## 15. Documentation and Architecture Decision Records

Initial documentation: - `README.md` - `docs/architecture/overview.md` -
`docs/guides/configuration.md` - `docs/guides/providers.md` -
`docs/guides/tools-and-permissions.md` - `docs/development/`

Candidate ADRs: 1. Rust modular monolith and no agent framework. 2.
Pi-inspired agent loop and Hilo-specific runtime boundaries. 3. Provider
interface and OpenAI/Ollama compatibility. 4. Tool registry and tool
execution contract. 5. Risk-based approval policy. 6. Session storage
format and branching strategy. 7. Project-aware context and advanced
context roadmap. 8. Skills and extension strategy. 9. Local
configuration and data directories. 10. CLI-first interface with future
TUI.

Each ADR should record context, decision, alternatives, consequences,
and status.

------------------------------------------------------------------------

## 16. Delivery Roadmap

### Phase 0 --- Foundation

-   Create the Rust project structure.
-   Establish configuration and local data paths.
-   Add error handling and structured logging.
-   Set up formatting, linting, and basic tests.
-   Write README and architecture overview.

### Phase 1 --- Minimal agent loop

-   Implement interactive CLI input/output.
-   Define provider request/response types.
-   Implement one provider adapter.
-   Support streamed text responses.
-   Implement a single-agent loop without tools.
-   Add basic session history in memory.

### Phase 2 --- Tool calling

-   Define tool schema and registry.
-   Parse streamed tool calls.
-   Implement tool argument validation.
-   Implement tool execution and structured results.
-   Add read, write, edit, and bash tools in stages.
-   Add permission checks and approval prompts.
-   Continue the agent loop after tool results.

### Phase 3 --- Coding-agent essentials

-   Add web_search and web_fetch tools.
-   Add repository scope enforcement.
-   Add output limits and timeouts.
-   Improve CLI tool activity display.
-   Add integration tests for tools and agent loop.

### Phase 4 --- Persistent sessions and project context

-   Persist session messages and tool events.
-   Continue and resume sessions.
-   Load project instructions.
-   Separate context assembly from the agent loop.
-   Add stable session entry IDs and parent references.

### Phase 5 --- Extensibility and context improvements

-   Add skills and reusable prompt templates.
-   Add custom tool registration through stable interfaces.
-   Design and implement a trusted extension mechanism if justified.
-   Add context usage tracking and compaction.
-   Add session branching when the storage model is ready.

### Phase 6 --- Polish and additional interfaces

-   Improve error recovery and cancellation.
-   Expand tests and documentation.
-   Improve provider/model selection.
-   Evaluate a TUI.
-   Evaluate optional sandbox integration.

### Future roadmap --- Explicitly retained

-   Advanced context management across conversation, project, and task
    scopes.
-   Selective retrieval, summarization, and token-aware context pruning.
-   Session branching and branch summaries.
-   Resumable execution where safe.
-   More provider adapters and model capabilities.
-   Executable extensions and a package/distribution mechanism.
-   Optional subagents or other advanced orchestration only if a
    concrete use case justifies them.
-   TUI and optional sandbox execution.

------------------------------------------------------------------------

## 17. MVP Definition and Acceptance Criteria

The first useful Hilo MVP should prove the complete single-agent tool
loop.

Acceptance criteria:

1.  The user can start Hilo in a repository.
2.  Hilo can connect to at least one OpenAI-compatible endpoint.
3.  Hilo can connect to a configured Ollama-compatible endpoint.
4.  The user can send a message and receive streamed output where
    supported.
5.  Hilo can expose tool definitions to the model.
6.  Hilo can receive and validate a tool call.
7.  Hilo can execute a read operation and return its result to the
    model.
8.  Hilo can complete another model turn after receiving the tool
    result.
9.  Hilo can create or edit a bounded file within the allowed repository
    scope.
10. Hilo can run a command subject to the approval policy.
11. Hilo records user messages, assistant messages, tool calls, and tool
    results in a local session.
12. Hilo can show a useful final response and a Git diff for file
    changes.
13. Core behavior can be tested with mocked providers without live API
    calls.

Subagents, Git worktrees, complex task scheduling, arbitrary executable
extensions, compaction, and TUI are not MVP acceptance requirements.

------------------------------------------------------------------------

## 18. Open Questions

These remain design tasks and should not be silently assumed:

### Agent loop

-   Exact internal event types for streamed text, tool calls, usage, and
    errors.
-   Maximum tool-call iterations per run.
-   Handling multiple tool calls in one assistant response.
-   Cancellation behavior during a provider request or tool execution.

### Providers

-   Exact OpenAI API compatibility mode.
-   Ollama API compatibility details.
-   How model capabilities are represented.
-   Retry and fallback policy.
-   Whether automatic endpoint selection is needed.

### Tools and permissions

-   Exact JSON Schema representation and validation library.
-   Command risk classification.
-   Approval duration: one call, one session, or remembered policy.
-   Path traversal and symlink policy.
-   Whether a sandbox is needed.

### Sessions

-   JSONL versus SQLite or a hybrid.
-   Exact session entry schema.
-   When to add branching.
-   Session naming and resume UX.
-   Export/import behavior.

### Context and resources

-   Project instruction filenames and precedence.
-   Context refresh behavior.
-   Skill discovery and loading rules.
-   Compaction trigger and summary format.

### Extensions

-   Whether external extensions are required.
-   If required, whether they use subprocesses, WASM, embedded
    scripting, or another mechanism.
-   Extension permissions, trust, compatibility, and packaging.

### Platform and release

-   Supported operating systems.
-   Installation/distribution format.
-   Versioning and upgrade strategy.

These open questions should be resolved only when the relevant
implementation phase approaches.
