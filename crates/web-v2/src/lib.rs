//! CDP-powered web search and browser automation for Hilo.
//!
//! This crate is a standalone library: it has **no dependency on `hilo-core`**.
//! It owns the Chrome DevTools Protocol client, the Chrome process lifecycle,
//! and the search-engine strategies. Hilo core wraps it in a thin `Tool`
//! adapter (`web_search_v2`) and supplies configuration, risk classification,
//! and the permission check, mirroring how `hilo-program` is adapted in core.
//!
//! The search orchestration sits behind the [`engine::Browser`] and
//! [`service::SearchBackend`] traits, so it is fully unit-testable with mocks
//! and never requires a live browser or network in the test suite.

pub mod cdp;
pub mod computer;
pub mod engine;
pub mod error;
pub mod policy;
pub mod search;
pub mod service;

pub use computer::{
    ComputerAction, ComputerBackend, ComputerObservation, PageElement, PageSnapshot, WebComputerV2,
};
pub use engine::{Browser, CdpBrowser, EngineConfig, KeyModifier, MouseButton};
pub use error::{Result, WebError};
pub use policy::validate_url;
pub use search::{SearchEngine, SearchResult, search};
pub use service::{Config, SearchBackend, WebSearchV2};
