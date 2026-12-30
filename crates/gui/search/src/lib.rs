//! Search feature: transcript find, picker filters, and composer completion.
//!
//! Depends only on `hilo-shared`; workspace and app consume these models and
//! views without reaching into search internals.

pub mod commands;
pub mod filters;
pub mod model;
pub mod search_view;
pub mod suggestions;

pub use commands::SearchCommand;
pub use model::{FindMatch, FindState, SearchEntry};
pub use search_view::{FindPanelData, render_find_panel};
