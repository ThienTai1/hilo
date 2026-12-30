//! Stable cross-feature capabilities and UI primitives for the Hilo GUI.
//!
//! This crate must not depend on any feature crate. Features depend on it in
//! one direction only.

pub mod composer;
pub mod external_editor;
pub mod markdown;
pub mod recent_items;
pub mod theme;
pub mod widgets;
