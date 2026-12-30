//! Session workspace feature: one tab's transcript, composer, modals, and
//! session operations.
//!
//! The app shell composes one [`WorkspaceView`] per tab. Feature crates
//! `hilo-search`, `hilo-settings`, and `hilo-shared` are used through their
//! `lib.rs` boundaries only.

pub mod channel;
pub mod commands;
pub mod model;
pub mod rename_dialog;
pub mod transcript;
pub mod workspace_view;

pub use rename_dialog::ForkEntry;
pub use workspace_view::{WorkspaceRequest, WorkspaceView};
