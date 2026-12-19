Note: This tree structure is for reference only—adapt it to fit your existing codebase as needed.

## Tree Folder

crates/
    core/
    tui/                      # Terminal UI layer (Ratatui + Crossterm)
        ├── Cargo.toml
        └── src/
            ├── lib.rs
            ├── app.rs                  # UI state machine, focus routing & render orchestration
            ├── event.rs                # Async event multiplexor (terminal input, ticks, core events)
            ├── keymap.rs               # Keybindings, leader-key sequences & action mapping
            ├── theme.rs                # Color palette, styles, markdown & diff themes
            │
            ├── components/             # Stateful, layout-level UI regions
            │   ├── mod.rs
            │   ├── header.rs           # Top bar: active model, workspace/branch, token usage
            │   ├── transcript.rs       # Scrollable message & stream viewport
            │   ├── tool_card.rs        # Collapsible tool execution & command output cards
            │   ├── composer.rs         # Multi-line input, @file, /slash & !shell triggers
            │   ├── status_bar.rs       # Bottom bar: agent status, key hints & notifications
            │   └── modals/
            │       ├── mod.rs
            │       ├── model_picker.rs     # Model & provider selector
            │       ├── session_picker.rs   # Session switcher & manager
            │       ├── command_palette.rs  # Quick command & slash-command search
            │       └── help_modal.rs       # Keybinding reference overlay
            │
            └── widgets/                # Reusable, stateless/custom rendering primitives
                ├── mod.rs
                ├── markdown.rs         # Markdown & syntax-highlighted code block renderer
                ├── diff_view.rs        # Unified/inline file diff renderer
                └── scrollable.rs       # Viewport wrapper syncing offset, scrollbar & auto-scroll
