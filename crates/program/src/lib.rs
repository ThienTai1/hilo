//! Code Mode: run one sandboxed JavaScript script that calls Hilo's tools as
//! functions.
//!
//! The model sees a single `execute` tool instead of the tool list. The script
//! runs in an embedded QuickJS engine with no filesystem, network, or clock of
//! its own: every effect goes through a host call that the caller resolves
//! through its own permission layer, exactly like a direct tool call.
//!
//! This crate owns only the interpreter and the host-call bridge. It has no
//! dependency on the agent, provider, configuration, or tool registry.

mod bridge;
mod definition;
mod helpers;
mod interpreter;
mod run;
mod text;
mod types;

pub use definition::{Definition, TOOL_NAME, definition, parameters};
pub use run::run;
pub use types::{Cancellation, HostCall, HostReply, Limits, Output, ProgramError};

#[cfg(test)]
mod tests;
