//! Transcript rendering: cached entry blocks, layout geometry, visible-line
//! collection, search highlighting, and tests.

mod blocks;
mod geometry;
mod highlight;
mod render;
mod text;

#[cfg(test)]
mod tests;

pub(crate) use blocks::TranscriptCache;
pub(crate) use geometry::TranscriptLayout;
#[allow(unused_imports)]
pub(crate) use geometry::{BackgroundRegion, EntryRegion};
#[cfg(test)]
pub(crate) use render::layout;
pub(crate) use render::transcript;
