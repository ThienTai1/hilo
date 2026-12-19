# Tools and Code Mode

Hilo's tool system enables the model to interact with the environment—reading files, running shell commands, managing permissions, and executing code scripts through a unified `execute` interface in Code Mode.

---

## Core Concepts

### Tool Call Structure

```rust
pub struct ToolCall {
    pub id: String,           // Unique identifier for this call
    pub name: String,         // Tool name (e.g., "read", "run_shell")
    pub arguments: Value,     // JSON object with parameters
}
```

### Tool Outcome Structure

```rust
pub struct ToolOutcome {
    pub content: String,      // Result or error message
    pub is_error: bool,       // Did this fail?
    pub ui_detail: Option<String>,  // Optional truncated preview for UI
}
```

---

## Default Tools Registry

### `read` — Read File

Reads text files or images from the repository.

| Parameter | Type   | Required | Description                                      |
|-----------|--------|----------|--------------------------------------------------|
| `path`    | string | Yes      | File path relative to repo root                  |

**Example:**
```json
{"path": "src/main.rs"}
```

---

### `run_shell` — Run Shell Command

Executes a shell command with configurable timeout and output limits.

| Parameter         | Type   | Required | Description                                           |
|-------------------|--------|----------|-------------------------------------------------------|
| `command`         | string | Yes      | Shell command to execute                              |
| `timeout_secs`    | number | No       | Timeout in seconds (default: 60)                      |

**Example:**
```json
{"command": "ls -la"}
```

---

### `write` — Write File

Creates or overwrites a file in the repository.

| Parameter        | Type   | Required | Description                                      |
|------------------|--------|----------|--------------------------------------------------|
| `path`           | string | Yes      | File path relative to repo root                  |
| `content`        | string | Yes      | File contents (text)                             |
| `confirm_write`  | boolean| No       | Flag for approval when auto_approve_shell=false   |

**Example:**
```json
{"path": "readme.md", "content": "# Hello World"}
```

---

### `edit` — Edit File (Multi-Line)

Reads, edits, and writes a file atomically.

| Parameter        | Type   | Required | Description                                      |
|------------------|--------|----------|--------------------------------------------------|
| `path`           | string | Yes      | File path to edit                                |
| `edits[]`        | array  | Yes      | Array of `{ oldText, newText }` edits            |

**Example:**
```json
{
  "path": "src/lib.rs",
  "edits": [
    {
      "oldText": "pub fn foo() {}",
      "newText": "pub fn bar() {}"
    }
  ]
}
```

---

### `list` — List Files

Lists files in a directory, optionally filtered.

| Parameter | Type   | Required | Description                                      |
|-----------|--------|----------|--------------------------------------------------|
| `path`    | string | No       | Directory path (default: repo root)              |
| `filter`  | string | No       | Glob filter (e.g., "*.rs", "test_*")            |

**Example:**
```json
{"path": ".", "filter": "*.rs"}
```

---

### `search_files` — Search for Files

Finds files by name or content.

| Parameter   | Type   | Required | Description                                      |
|-------------|--------|----------|--------------------------------------------------|
| `pattern`   | string | Yes      | File name pattern                               |
| `query`     | string | No       | Content search query (if provided)               |
| `path`      | string | No       | Search directory (default: repo root)            |

**Example:**
```json
{"pattern": "Cargo.toml"}
```

---

### `create_file` — Create New File

Creates a new file with content.

| Parameter        | Type   | Required | Description                                      |
|------------------|--------|----------|--------------------------------------------------|
| `path`           | string | Yes      | Full path including filename                      |
| `content`        | string | Yes      | Initial file contents                             |
| `overwrite`      | boolean| No       | Allow overwrite if exists (default: false)        |

**Example:**
```json
{"path": "src/helper.rs", "content": "// helper module"}
```

---

### `run_python` — Run Python Script

Executes a Python script with timeout.

| Parameter | Type   | Required | Description                                      |
|-----------|--------|----------|--------------------------------------------------|
| `script`  | string | Yes      | Python code to execute                           |
| `timeout_secs` | number | No       | Timeout in seconds (default: 60)                 |

**Example:**
```json
{"script": "print('hello')"}
```

---

### `run_rust` — Run Rust Script

Compiles and runs a standalone Rust binary.

| Parameter | Type   | Required | Description                                      |
|-----------|--------|----------|--------------------------------------------------|
| `code`    | string | Yes      | Rust source code                                 |
| `timeout_secs` | number | No       | Timeout in seconds (default: 60)                 |

**Example:**
```json
{"code": "fn main() { println!(\"hello\"); }"}
```

---

## Code Mode: The `execute` Tool

In **Code Mode**, tools are replaced by a single `execute` tool that takes a JSON object with a `mode` field. This consolidates all operations into one callable interface.

### Structure

| Parameter   | Type        | Required | Description                                      |
|-------------|-------------|----------|--------------------------------------------------|
| `code`      | string      | Yes      | Code snippet or command to execute               |
| `mode`      | enum        | Yes      | Execution mode: `"shell"`, `"file"`, `"edit"`    |
| `path`      | string      | No       | File path for file/edit modes                     |
| `content`   | string      | No       | Content for write/edit modes                      |
| `edits[]`   | array       | No       | Edits for edit mode                               |
| `command`   | string      | No       | Command for shell mode                            |
| `script`    | string      | No       | Script for python/rust modes                       |

### Modes

#### `"shell"` — Run Shell Command

```json
{
  "code": {
    "mode": "shell",
    "command": "git status"
  }
}
```

---

#### `"file"` — Read File

```json
{
  "code": {
    "mode": "file",
    "path": "src/main.rs"
  }
}
```

---

#### `"write"` — Write File

```json
{
  "code": {
    "mode": "write",
    "path": "readme.md",
    "content": "# Project\nThis is Hilo."
  }
}
```

---

#### `"edit"` — Edit File

```json
{
  "code": {
    "mode": "edit",
    "path": "src/lib.rs",
    "edits": [
      {
        "oldText": "pub fn foo() {}",
        "newText": "pub fn bar() {}"
      }
    ]
  }
}
```

---

#### `"list"` — List Files

```json
{
  "code": {
    "mode": "list",
    "path": ".",
    "filter": "*.rs"
  }
}
```

---

## Permission Layer Integration

All tools go through the `PermissionLayer` before execution:

1. **Risk assessment**: Each tool is classified (read, write, destructive)
2. **Policy check**: Based on settings (`allow_repo_reads`, `auto_approve_shell`, etc.)
3. **Decision flow**:
   - `Deny` → immediate rejection
   - `Allow` → auto-approved (no user prompt)
   - `Ask` → show approval modal in TUI

---

## Code Mode Architecture

### Interpreter Host Bridge

```rust
struct HostCall {
    name: String,              // e.g., "read", "write"
    arguments: Value,
    reply: mpsc::Sender<HostReply>,
}

enum HostReply {
    ok(String),
    error(String),
}
```

### Blocking Thread Execution

Code Mode runs on a blocking thread to avoid blocking the async runtime:

1. User submits `/model cloud execute` command
2. Interpreter spawns blocking thread with code
3. Interpreter parses JSON into `HostCall`s
4. Each call goes through `execute_call()` for approval
5. Results posted back via channel
6. Main async loop handles UI updates

### Safety Constraints

- **Timeout**: Configurable per operation (default 60s)
- **Output limits**: Truncate large outputs (default 100KB)
- **File limits**: Max lines read/written (configurable)
- **Path validation**: Reject paths outside repo unless explicitly allowed
- **Cancellation**: Cooperative cancellation via watch channel

---

## Future Work (TODO)

- [ ] Add diff view for edit operations
- [ ] Support multi-file batch operations
- [ ] Add undo/redo history for edits
- [ ] Preview changes before committing
- [ ] Implement file watchers for incremental sync
- [ ] Add tool call caching for repeated queries
- [ ] Integrate with external LSP servers

---

## Test Coverage

Tools are tested in `tests/tools.rs`:

```rust
#[test]
fn test_read_tool() { ... }
#[test]
fn test_run_shell_tool() { ... }
#[test]
fn test_write_tool() { ... }
#[test]
fn test_edit_tool() { ... }
#[test]
fn test_list_tool() { ... }
```

---

## File Paths

| File | Purpose |
|------|---------|
| `src/agent/core.rs` | Agent loop with tool execution |
| `src/tools/mod.rs` | Tool trait and registry |
| `src/tools/default_registry.rs` | Built-in tools |
| `src/program/mod.rs` | Code Mode interpreter |
| `src/permission/mod.rs` | Permission layer |

---

## Key Statistics

- **Built-in tools**: 7 (read, write, edit, list, search_files, run_shell, create_file)
- **Tool timeout**: Default 60s per execution
- **Output limit**: 100KB truncated display
- **Read limit**: 400 lines max for safety
- **Code Mode tool**: Single `execute` with mode enum

---

*Part of Hilo Architecture documentation.*
