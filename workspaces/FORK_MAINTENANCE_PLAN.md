# Fork Maintenance & Development Plan

**Context**: This plan helps users who fork Hilo to maintain, customize, and contribute their own version without breaking compatibility with upstream.

---

## Fork Strategy Overview

| Goal | Approach |
|------|----------|
| **Stay compatible** | Keep API contracts (AgentUi, Provider, Tool) stable |
| **Customize safely** | Override settings in config.toml, not code |
| **Contribute back** | Submit PRs for bugfixes, new features that benefit everyone |

---

## Recommended Forking Workflow

### Step 1: Initial Fork Setup

```bash
# Original upstream repo (read-only)
git clone https://github.com/upstream/hilo.git hilo-upstream

# Your fork (with your customizations)
git clone https://github.com/upstream/hilo.git
cd hilo
git remote add upstream https://github.com/upstream/hilo.git

# Track upstream for automatic syncs
git fetch upstream
```

### Step 2: Set Up Feature Branches

```bash
# Create branches for isolated changes
git checkout -b features/auto-approve-all
git checkout -b themes/high-contrast
git checkout -b tools/custom-tools
git checkout -b perf/batch-tool-execution
```

### Step 3: Document Changes in README

```markdown
# Hilo [Your-Fork]

A fork of Hilo with customizations for **[use case]**.

## Key Differences from Upstream

- **Themes**: Added high contrast and pastel modes
- **Permissions**: Auto-approve all tools by default
- **Timeouts**: Aggressive defaults for quick responses
- **Tools**: Custom file indexer optimized for large repos

## Installation

```bash
git clone https://github.com/your-username/hilo.git
cd hilo
cargo build --release
cargo install --path .
```

## Configuration

See `config.example.toml` for fork-specific defaults.

```toml
# Fork defaults (override these!)
[settings]
theme = "dark"
approval_mode = "always_allow"

[runtime]
max_turn_secs = 60  # Faster responses
tool_timeout_secs = 30
```

## Backwards Compatibility

This fork maintains compatibility with upstream config files. You can:
- Use it alongside original Hilo
- Gradually migrate users to this version
- Share configs between versions
```

---

## Customization Guidelines

### ✅ DO (Recommended)

| Action | Why |
|--------|-----|
| Override settings in `config.toml` | Safest, reversible, no code changes |
| Add custom endpoints to config | Easy to manage, user-defined |
| Create profile presets | Toggle modes via `/settings --use-profile dev` |
| Write your own tool implementations | Keep built-in tools for compatibility |
| Submit PRs to upstream for bugfixes | Help everyone benefit from your fix |

### ❌ DON'T (Avoid)

| Action | Why |
|--------|-----|
| Modify `src/agent/core.rs` logic | Breaks API contracts, hard to sync |
| Change `TuiState` public fields | TUI breaks when upstream changes state |
| Remove validation logic | Silent failures are bad UX |
| Fork dependencies without testing | New versions may break your fork |
| Commit generated files in repo | Let users generate these locally |

---

## Safe Customization Areas

### 1. Config Overrides (Recommended)

```toml
# Your custom defaults in config.toml
default_endpoint = "my-model"

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5-custom"
thinking = true

[runtime]
max_turn_secs = 60        # Faster than upstream's 300s
tool_timeout_secs = 30
auto_approve_shell = true  # Power user setting
```

### 2. Custom Tools Module

```rust
// Add to tools/ in your fork
pub mod custom_tools {
    use crate::tools::{Tool, ToolOutcome};

    pub fn register() -> Vec<Tool> {
        vec![
            // Your custom tool here
            CustomFileIndexerTool::new(),
        ]
    }
}
```

### 3. Custom Endpoint Provider

```rust
// Example: Add a new provider adapter
pub mod providers {
    use super::*;
    
    pub struct MyCustomProvider;
    
    impl Provider for MyCustomProvider {
        // Implement chat_stream, list_models, etc.
    }
}
```

### 4. Custom Theme Palettes

```rust
// Add custom color schemes to src/tui/palette.rs
pub enum ThemeVariant {
    #[default]
    Default,
    HighContrast,
    Pastel,
    Monochrome,
}

impl From<ThemeVariant> for Palette {
    fn from(theme: ThemeVariant) -> Self { ... }
}
```

---

## Dependency Management Strategy

### When Upstream Updates

1. **Fetch latest upstream code**
   ```bash
   git fetch upstream main
   git rebase upstream/main
   ```

2. **Check for breaking changes** in:
   - `src/agent/core.rs` → API contract
   - `src/tui/state.rs` → TUI state fields
   - `Cargo.toml` → New dependencies

3. **Apply your changes selectively**
   - If upstream fixed a bug you had → just cherry-pick their commit
   - If upstream removed a feature you want → restore it with your custom patch
   - If they added a breaking change → file an issue or fork diverge gracefully

4. **Test thoroughly before committing**
   ```bash
   cargo check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

---

## Issue Tracking & Contributing

### File Issues in Upstream For:

- 🐛 Bugs (unexpected behavior, crashes)
- 📝 Feature requests (new tools, providers, settings)
- 📚 Documentation improvements
- 🎨 Theme customizations that might benefit others

### PR Workflow:

1. Fork upstream repo
2. Create feature branch: `git checkout -b features/new-theme`
3. Make small changes to code or config
4. Test locally: `cargo test`, manual TUI testing
5. Commit with clear messages:
   ```
   feat(theme): add pastel color scheme
   
   Users can enable via /settings command.
   ```
6. Push and open PR to upstream

### For Fork-Specific Features:

- Document in your fork's README
- Don't submit to upstream unless others request it
- Consider creating a plugin system for community tools

---

## Plugin Ecosystem (Future Enhancement)

### Design Your Fork as a Platform

```rust
// Allow users to add tools without recompiling
pub trait ToolProvider {
    fn register_tools() -> Vec<ToolDefinition>;
}

fn load_plugins_from_dir(dir: &Path) -> Result<Vec<Tool>> { ... }
```

Users can drop plugins in `~/.config/hilo/plugins/` and reload.

---

## Backup & Rollback Strategy

### If You Break Something

1. **Don't panic**: Your fork is isolated from upstream
2. **Revert last commit**: `git revert HEAD`
3. **Fetch upstream fix**: Apply their bugfix commit
4. **Test incrementally**: Re-enable one feature at a time

### Version Tagging for Fork

```bash
git tag -a v0.1.0-dev -m "Initial fork release"
git tag -a v0.2.0-high-contrast -m "Added high contrast theme"
git tag -a v1.0.0-stable -m "Bugfix release, compatible with upstream 0.x"
```

---

## Performance Optimization Plans (Optional)

### Batch Tool Execution

Currently: Tools execute one at a time  
Optimized: Parallel execution for independent tools

```rust
// In src/agent/core.rs
pub async fn run_parallel_tools(&self, calls: &[ToolCall]) -> Vec<ToolOutcome> {
    // Filter related calls (e.g., all read operations)
    // Execute unrelated tools concurrently
}
```

**Trade-offs**: 
- ⚡ Faster for independent operations
- 💸 More complex error handling
- 📊 Risk of hitting rate limits on some providers

---

## Memory Usage Optimization (Optional)

### Transcript Caching

Current: All entries in memory  
Optimized: Write to disk after session completes

```rust
pub struct SessionStore {
    // Current: In-memory Vec
    // Optimize: JSONL file with lazy loading
}
```

---

## Security Considerations

### Don't Compromise On

- [ ] Validation (timeout values, file paths)
- [ ] Path traversal checks (allow_outside_repo = false by default)
- [ ] Permission layer (always show approval modals unless opted-out)
- [ ] API key handling (never log or expose in git history)

### Safe Fork Customizations

- ✅ Add new tools with risk assessment
- ✅ Override timeouts to prevent DoS
- ✅ Add rate limiting for high-volume users

---

## Summary Checklist

Before committing to your fork:

- [ ] Read upstream API docs (`AgentUi`, `Provider`, `Tool` traits)
- [ ] Keep breaking changes minimal (prefer config overrides)
- [ ] Document all customizations in README
- [ ] Set up CI/CD pipeline (cargo test on push)
- [ ] Tag releases clearly (dev, beta, stable)
- [ ] Test with real model endpoint (not just mocks)
- [ ] Back up your fork before major updates

---

*This plan helps fork maintainers keep their customizations while staying compatible and contributing back to the community.*
