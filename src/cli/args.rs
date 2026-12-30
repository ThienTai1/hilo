//! Command-line argument and subcommand definitions.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Hilo: a personal, Pi-inspired AI coding agent.
#[derive(Debug, Parser)]
#[command(name = "hilo", version, about)]
pub struct Cli {
    /// Repository to operate in (defaults to the current directory)
    #[arg(long, short = 'C', value_name = "DIR")]
    pub project: Option<PathBuf>,

    /// Path to a config.toml
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Configured endpoint name to use for a new session
    #[arg(long, short = 'e', value_name = "NAME")]
    pub endpoint: Option<String>,

    /// Resume a specific session by id
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,

    /// Continue the most recent session for this project
    #[arg(long = "continue")]
    pub continue_latest: bool,

    /// Run a single prompt non-interactively, then exit
    #[arg(long, short = 'p', value_name = "PROMPT")]
    pub print: Option<String>,

    /// Use the full-screen Ratatui interface instead of the default GUI
    #[arg(long, short = 't', conflicts_with = "gui")]
    pub tui: bool,

    /// Use the native GPUI desktop interface (default when a display is available)
    #[arg(long)]
    pub gui: bool,

    /// Advertise one `execute` tool that runs scripts calling the other tools
    #[arg(long = "code-mode")]
    pub code_mode: bool,

    /// List sessions for this project, then exit
    #[arg(long)]
    pub list_sessions: bool,

    /// Enable debug logging
    #[arg(long, short = 'v')]
    pub verbose: bool,

    /// Write opt-in diagnostic trace events (JSONL) for this run
    #[arg(long)]
    pub trace: bool,

    /// Trace file path (implies tracing when passed with a run)
    #[arg(long, value_name = "FILE")]
    pub trace_file: Option<PathBuf>,

    /// Manage provider authentication or saved sessions
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Log in, log out, or inspect provider credentials
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// Check or request macOS desktop permissions
    Desktop {
        #[command(subcommand)]
        command: DesktopCommand,
    },
    /// List, rename, export, or import saved sessions
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Inspect the opt-in diagnostic trace log
    Trace {
        /// Print raw JSONL records instead of formatted lines
        #[arg(long)]
        json: bool,
        /// Show only the most recent N records (0 shows all)
        #[arg(long, default_value_t = 50, value_name = "N")]
        last: usize,
        /// Keep printing new records as they are appended
        #[arg(long, short = 'f')]
        follow: bool,
        /// Print the trace file path and exit
        #[arg(long)]
        path: bool,
        /// Only show records for this session id or prefix
        #[arg(long, value_name = "ID")]
        session: Option<String>,
        /// Only show matching events (exact name or name prefix)
        #[arg(long, value_name = "EVENT")]
        event: Option<String>,
        /// Minimum level to show: info, warn, or error
        #[arg(long, value_name = "LEVEL")]
        level: Option<String>,
        /// Disable ANSI colors in formatted output
        #[arg(long)]
        no_color: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DesktopCommand {
    /// Check macOS Accessibility and Screen Recording permissions
    Permissions {
        /// Trigger macOS prompts for missing permissions
        #[arg(long)]
        request: bool,
        /// Open System Settings for each missing permission
        #[arg(long)]
        open_settings: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum SessionCommand {
    /// List sessions for this project
    List,
    /// Change a session's title (omit the title to clear it)
    Rename {
        /// Session id or unique id prefix
        id: String,
        /// New display title
        title: Option<String>,
    },
    /// Export a session archive as JSON
    Export {
        /// Session id or unique id prefix
        id: String,
        /// Destination file (defaults to hilo-session-<id>.json in the project)
        path: Option<PathBuf>,
    },
    /// Import a session archive as a new session in this project
    Import {
        /// Archive file written by `hilo session export`
        path: PathBuf,
    },
    /// Delete a saved session (metadata and entry log)
    Delete {
        /// Session id or unique id prefix
        id: String,
    },
    /// Fork a session into a new independent session
    Fork {
        /// Session id or unique id prefix
        id: String,
        /// Fork through this 1-based message number instead of the latest
        #[arg(long, value_name = "MESSAGE")]
        at: Option<usize>,
        /// Optional title for the fork
        title: Option<String>,
    },
    /// Summarize a session's active context into an appended note
    Compact {
        /// Session id or unique id prefix
        id: String,
        /// Optional focus instructions for the summary
        instructions: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AuthCommand {
    /// Log in to a provider (defaults to an interactive picker)
    Login {
        /// Provider id or alias, e.g. anthropic, openai, google, openrouter, copilot, codex
        provider: Option<String>,
        /// Use API-key login instead of OAuth where both are available
        #[arg(long)]
        api_key: bool,
        /// Do not try to open a browser
        #[arg(long)]
        no_browser: bool,
    },
    /// Remove a stored credential
    Logout { provider: Option<String> },
    /// Show configured providers and where their credentials come from
    Status { provider: Option<String> },
}
