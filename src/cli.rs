//! Command-line argument parsing, subcommands, and interactive/non-interactive
//! execution. Focused concerns live in submodules and public definitions are
//! re-exported here.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use crate::agent::{AgentUi, NonInteractiveUi, ToolScope};
use crate::app::App;
use crate::auth::{
    AuthEvent, AuthInteraction, AuthManager, AuthOption, AuthPrompt, LoginOptions, PROVIDERS,
};
use crate::error::{HiloError, Result};
use crate::interaction::{QuestionAnswer, QuestionRequest, QuestionResponse, UserQuestion};
use crate::permission::ApprovalRequest;
use crate::provider::ToolCall;
use crate::session::Session;
use crate::tools::ToolOutcome;

mod args;
mod auth;
mod chat;
mod commands;
mod ui;

pub use args::{AuthCommand, Cli, Command, DesktopCommand, SessionCommand};
pub use commands::run;

#[cfg(test)]
mod tests;
