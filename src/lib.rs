//! Hilo: a personal, Pi-inspired AI coding agent.
//!
//! The crate is a modular monolith. The [`agent`] core never depends on the
//! terminal; the [`cli`] layer is only one possible client of [`app`].

pub mod agent;
pub mod app;
pub mod cli;
pub mod config;
pub mod context;
pub mod error;
pub mod permission;
pub mod program;
pub mod project;
pub mod provider;
pub mod resources;
pub mod session;
pub mod telemetry;
pub mod tools;
pub mod tui;

pub use error::{HiloError, Result};
