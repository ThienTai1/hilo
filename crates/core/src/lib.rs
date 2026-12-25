//! Presentation independent runtime and agent core.
pub mod agent;
pub mod app;
pub mod auth;
pub mod checkpoint;
pub mod config;
pub mod context;
pub mod error;
pub mod interaction;
pub mod mcp;
pub mod permission;
pub mod program;
pub mod project;
pub mod provider;
pub mod resources;
pub mod sandbox;
pub mod session;
pub mod subagent;
pub mod tools;
pub mod trace;
pub mod update;

pub use error::{HiloError, Result};
