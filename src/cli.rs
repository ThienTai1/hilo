use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use clap::{Parser, Subcommand};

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

    /// Use the full-screen Ratatui interface
    #[arg(long, short = 't')]
    pub tui: bool,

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

pub async fn run(cli: Cli) -> Result<()> {
    if let Some(Command::Auth { command }) = &cli.command {
        return run_auth(command.clone()).await;
    }

    let app = App::bootstrap(
        cli.project.clone(),
        cli.config.clone(),
        cli.endpoint.clone(),
    )?;

    if let Some(Command::Trace {
        json,
        last,
        follow,
        path,
    }) = &cli.command
    {
        let trace_path = cli.trace_file.clone().unwrap_or_else(|| app.trace_path());
        return run_trace_command(&trace_path, *json, *last, *follow, *path).await;
    }

    if let Some(Command::Session { command }) = &cli.command {
        return run_session_command(&app, command.clone()).await;
    }

    if let Some(trace_path) = app.init_trace(cli.trace, cli.trace_file.clone())? {
        if cli.trace || cli.trace_file.is_some() {
            eprintln!("trace: {}", trace_path.display());
        }
    }

    if cli.code_mode {
        app.set_tool_mode(crate::config::ToolMode::Code);
    }

    if cli.list_sessions {
        list_sessions(&app)?;
        return Ok(());
    }

    let mut session = select_session(&app, &cli)?;

    if let Some(prompt) = cli.print.clone() {
        let mut ui = NonInteractiveUi::default();
        let outcome = app.run_turn(&mut session, &prompt, &mut ui).await?;
        println!();
        report_usage(&outcome);
        if ui.denied > 0 {
            eprintln!(
                "{} operation(s) were denied in non-interactive mode",
                ui.denied
            );
        }
        return Ok(());
    }

    if cli.tui {
        return hilo_tui::run(app, session).await;
    }

    interactive(&app, &mut session).await
}

fn select_session(app: &App, cli: &Cli) -> Result<Session> {
    if let Some(id) = &cli.session {
        return app.resume_session(id);
    }
    if cli.continue_latest {
        if let Some(session) = app.latest_session()? {
            return Ok(session);
        }
        eprintln!("no previous session for this project; starting a new one");
    }
    app.new_session()
}

async fn run_trace_command(
    path: &Path,
    json: bool,
    last: usize,
    follow: bool,
    print_path: bool,
) -> Result<()> {
    if print_path {
        println!("{}", path.display());
        return Ok(());
    }
    if !path.exists() {
        return Err(HiloError::Config(format!(
            "trace file '{}' does not exist; run with --trace or HILO_TRACE=1 first",
            path.display()
        )));
    }
    let mut printed = 0usize;
    let mut first = true;
    loop {
        let lines = crate::trace::tail_lines(path, 0)?;
        let start = if first {
            first = false;
            if last == 0 || lines.len() <= last {
                0
            } else {
                lines.len() - last
            }
        } else {
            printed.min(lines.len())
        };
        for line in &lines[start..] {
            if json {
                println!("{line}");
            } else {
                println!("{}", crate::trace::format_line(line));
            }
        }
        printed = lines.len();
        if !follow {
            return Ok(());
        }
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
        }
    }
}

fn list_sessions(app: &App) -> Result<()> {
    let sessions = app.sessions()?;
    if sessions.is_empty() {
        println!("No sessions for {}", app.project_dir.display());
        return Ok(());
    }
    for meta in sessions {
        let title = meta.title.as_deref().unwrap_or("(untitled)");
        println!(
            "{}  {}  {}/{}  {}",
            meta.id,
            meta.updated_at.format("%Y-%m-%d %H:%M"),
            meta.endpoint,
            meta.model,
            title
        );
    }
    Ok(())
}

async fn run_session_command(app: &App, command: SessionCommand) -> Result<()> {
    match command {
        SessionCommand::List => list_sessions(app),
        SessionCommand::Rename { id, title } => {
            let mut session = app.resume_session(&id)?;
            app.rename_session(&mut session, title.as_deref())?;
            let name = session.meta.display_name();
            println!("renamed session {} to {name}", session.meta.id);
            Ok(())
        }
        SessionCommand::Export { id, path } => {
            let session = app.resume_session(&id)?;
            let path = path.unwrap_or_else(|| app.default_export_path(&session));
            let written = app.export_session(&session, &path)?;
            println!(
                "exported session {} to {}",
                session.meta.id,
                written.display()
            );
            Ok(())
        }
        SessionCommand::Import { path } => {
            let session = app.import_session(&path)?;
            println!(
                "imported session {} ({})",
                session.meta.id,
                session.meta.display_name()
            );
            Ok(())
        }
        SessionCommand::Delete { id } => {
            let meta = app.delete_session(&id)?;
            println!("deleted session {} ({})", meta.id, meta.display_name());
            Ok(())
        }
        SessionCommand::Fork { id, at, title } => {
            let source = app.resume_session(&id)?;
            let forked = match at {
                Some(0) => {
                    return Err(HiloError::Session("message numbers start at 1".to_string()));
                }
                Some(number) => app.fork_session_at(&source, number - 1, title.as_deref())?,
                None => app.fork_session(&source, title.as_deref())?,
            };
            println!(
                "forked session {} from {} ({})",
                forked.meta.id,
                source.meta.id,
                forked.meta.display_name()
            );
            Ok(())
        }
        SessionCommand::Compact { id, instructions } => {
            let mut session = app.resume_session(&id)?;
            let outcome = app
                .compact_session(&mut session, instructions.as_deref())
                .await?;
            println!(
                "compacted session {} ({} entries summarized)",
                session.meta.id, outcome.entries_summarized
            );
            println!("{}", outcome.summary);
            Ok(())
        }
    }
}

async fn run_auth(command: AuthCommand) -> Result<()> {
    let manager = AuthManager::from_env();
    match command {
        AuthCommand::Login {
            provider,
            api_key,
            no_browser,
        } => {
            let mut ui = CliAuthInteraction::new(!no_browser);
            manager
                .login(
                    provider.as_deref(),
                    LoginOptions {
                        force_api_key: api_key,
                    },
                    &mut ui,
                )
                .await?;
            Ok(())
        }
        AuthCommand::Logout { provider } => {
            let mut ui = CliAuthInteraction::new(false);
            logout_provider(&manager, provider.as_deref(), &mut ui).await
        }
        AuthCommand::Status { provider } => print_auth_status(&manager, provider.as_deref()),
    }
}

async fn logout_provider(
    manager: &AuthManager,
    provider: Option<&str>,
    interaction: &mut dyn AuthInteraction,
) -> Result<()> {
    let selected = match provider {
        Some(provider) => provider.trim().to_string(),
        None => {
            let stored: Vec<_> = manager
                .status(None)?
                .into_iter()
                .filter(|status| status.stored_type.is_some())
                .collect();
            match stored.len() {
                0 => {
                    println!("No stored credentials. Run `hilo auth login` first.");
                    return Ok(());
                }
                1 => stored[0].provider.clone(),
                _ => {
                    let options: Vec<AuthOption> = stored
                        .iter()
                        .map(|status| AuthOption::new(status.provider.clone(), status.name.clone()))
                        .collect();
                    interaction
                        .prompt(AuthPrompt::select(
                            "Select a provider to log out of:",
                            options,
                            None,
                        ))
                        .await?
                }
            }
        }
    };
    let status = manager
        .status(Some(&selected))
        .map(|mut statuses| statuses.pop())
        .ok()
        .flatten();
    let name = status
        .as_ref()
        .map(|status| status.name.clone())
        .unwrap_or_else(|| selected.clone());
    if manager.logout(&selected)? {
        println!("Logged out of {name}");
    } else {
        println!("{name} has no stored credential");
    }
    Ok(())
}

fn print_auth_status(manager: &AuthManager, provider: Option<&str>) -> Result<()> {
    for status in manager.status(provider)? {
        if !status.configured {
            println!("{}: not configured", status.name);
            continue;
        }
        let mut details = Vec::new();
        if let Some(source) = status.source {
            details.push(source);
        }
        if let Some(account) = status.account_id {
            details.push(format!("account {account}"));
        }
        if let Some(expires) = status.expires_at_ms {
            let expires = chrono::DateTime::from_timestamp_millis(expires as i64)
                .map(|time| time.format("%Y-%m-%d %H:%M UTC").to_string())
                .unwrap_or_else(|| expires.to_string());
            if status.expires_soon {
                details.push(format!("expires {expires} (refreshes on next request)"));
            } else {
                details.push(format!("expires {expires}"));
            }
        }
        println!("{}: configured ({})", status.name, details.join(", "));
    }
    Ok(())
}

fn provider_ids() -> String {
    PROVIDERS
        .iter()
        .map(|spec| spec.id)
        .collect::<Vec<_>>()
        .join(", ")
}

struct CliAuthInteraction {
    allow_browser: bool,
}

impl CliAuthInteraction {
    fn new(allow_browser: bool) -> Self {
        Self { allow_browser }
    }
}

fn read_prompt_line(message: &str) -> Result<String> {
    print!("{message} ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|error| HiloError::Auth(format!("failed to read input: {error}")))?;
    Ok(line.trim_end_matches(['\r', '\n']).trim().to_string())
}

#[async_trait]
impl AuthInteraction for CliAuthInteraction {
    async fn prompt(&mut self, prompt: AuthPrompt) -> Result<String> {
        match prompt {
            AuthPrompt::Text { message, .. }
            | AuthPrompt::Secret { message, .. }
            | AuthPrompt::ManualCode { message, .. } => read_prompt_line(&message),
            AuthPrompt::Select {
                message,
                options,
                default,
            } => {
                if options.is_empty() {
                    return Err(HiloError::Auth("no options available".to_string()));
                }
                println!("{message}");
                for (index, option) in options.iter().enumerate() {
                    let marker = if default.as_deref() == Some(option.id.as_str()) {
                        " (default)"
                    } else {
                        ""
                    };
                    match &option.description {
                        Some(description) if !description.is_empty() => {
                            println!(
                                "  {}. {} — {}{marker}",
                                index + 1,
                                option.label,
                                description
                            );
                        }
                        _ => println!("  {}. {}{marker}", index + 1, option.label),
                    }
                }
                loop {
                    let answer = read_prompt_line("Select:")?;
                    let answer = if answer.is_empty() {
                        default.clone().unwrap_or_else(|| options[0].id.clone())
                    } else {
                        answer
                    };
                    if let Ok(number) = answer.parse::<usize>()
                        && (1..=options.len()).contains(&number)
                    {
                        return Ok(options[number - 1].id.clone());
                    }
                    if let Some(option) = options.iter().find(|option| {
                        option.id.eq_ignore_ascii_case(&answer)
                            || option.label.eq_ignore_ascii_case(&answer)
                    }) {
                        return Ok(option.id.clone());
                    }
                    eprintln!("invalid selection '{answer}'");
                }
            }
        }
    }

    fn notify(&mut self, event: AuthEvent) {
        match event {
            AuthEvent::Url { url, instructions } => {
                if let Some(instructions) = instructions {
                    println!("{instructions}");
                }
                println!("Open this URL to continue:\n{url}");
            }
            AuthEvent::DeviceCode {
                user_code,
                verification_uri,
                expires_in_seconds,
                ..
            } => {
                println!("Open {verification_uri} and enter code: {user_code}");
                if let Some(seconds) = expires_in_seconds {
                    println!("Code expires in {} seconds.", seconds);
                }
            }
            AuthEvent::Progress(message) | AuthEvent::Info(message) => println!("{message}"),
        }
    }

    fn allow_browser(&self) -> bool {
        self.allow_browser
    }
}

async fn interactive(app: &App, session: &mut Session) -> Result<()> {
    println!(
        "Hilo {} | project: {} | session: {}",
        env!("CARGO_PKG_VERSION"),
        app.project_dir.display(),
        session.meta.id
    );
    println!("Type /help for commands, /quit to exit.\n");

    loop {
        print!("› ");
        io::stdout().flush()?;

        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim();

        if line.is_empty() {
            continue;
        }

        if line == "/login" || line.starts_with("/login ") {
            let provider = line
                .strip_prefix("/login")
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let mut ui = CliAuthInteraction::new(true);
            if let Err(error) = app
                .auth()
                .login(provider, LoginOptions::default(), &mut ui)
                .await
            {
                eprintln!("login failed: {error}");
            }
            continue;
        }
        if line == "/logout" || line.starts_with("/logout ") {
            let provider = line
                .strip_prefix("/logout")
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let mut ui = CliAuthInteraction::new(false);
            if let Err(error) = logout_provider(app.auth(), provider, &mut ui).await {
                eprintln!("logout failed: {error}");
            }
            continue;
        }

        if line == "/resume" || line.starts_with("/resume ") {
            let query = line.strip_prefix("/resume").unwrap_or_default().trim();
            if query.is_empty() {
                list_sessions(app)?;
                continue;
            }
            match app.resume_session(query) {
                Ok(resumed) => {
                    *session = resumed;
                    println!(
                        "resumed session {} ({})",
                        session.meta.id,
                        session.meta.display_name()
                    );
                }
                Err(error) => eprintln!("resume failed: {error}"),
            }
            continue;
        }
        if line == "/rename" || line.starts_with("/rename ") {
            let title = line.strip_prefix("/rename").unwrap_or_default().trim();
            if title.is_empty() {
                println!(
                    "session {}: {}",
                    session.meta.id,
                    session.meta.title.as_deref().unwrap_or("(untitled)")
                );
                continue;
            }
            match app.rename_session(session, Some(title)) {
                Ok(()) => println!("renamed session to {title}"),
                Err(error) => eprintln!("rename failed: {error}"),
            }
            continue;
        }
        if line == "/export" || line.starts_with("/export ") {
            let raw = line.strip_prefix("/export").unwrap_or_default().trim();
            let path = if raw.is_empty() {
                app.default_export_path(session)
            } else {
                PathBuf::from(raw)
            };
            match app.export_session(session, &path) {
                Ok(path) => println!("exported session to {}", path.display()),
                Err(error) => eprintln!("export failed: {error}"),
            }
            continue;
        }
        if line == "/import" || line.starts_with("/import ") {
            let raw = line.strip_prefix("/import").unwrap_or_default().trim();
            if raw.is_empty() {
                eprintln!("usage: /import <path>");
                continue;
            }
            match app.import_session(Path::new(raw)) {
                Ok(imported) => {
                    *session = imported;
                    println!(
                        "imported session {} ({})",
                        session.meta.id,
                        session.meta.display_name()
                    );
                }
                Err(error) => eprintln!("import failed: {error}"),
            }
            continue;
        }

        if line == "/reload" || line.starts_with("/reload ") {
            if line != "/reload" {
                eprintln!("usage: /reload");
                continue;
            }
            let resources = app.reload_resources();
            println!(
                "reloaded {} instruction file(s) and {} skill(s)",
                resources.sources.len(),
                resources.skills.len()
            );
            for source in &resources.sources {
                println!("  instruction: {}", source.display());
            }
            for skill in resources
                .skills
                .iter()
                .filter(|skill| !skill.disable_model_invocation)
            {
                println!("  skill: {} — {}", skill.name, skill.description);
            }
            continue;
        }

        if line == "/init" || line.starts_with("/init ") {
            if line != "/init" {
                eprintln!("usage: /init");
                continue;
            }
            match app.init_project_instructions() {
                Ok(path) => println!("created {}", path.display()),
                Err(error) => eprintln!("init failed: {error}"),
            }
            continue;
        }

        if line == "/pin" || line.starts_with("/pin ") {
            let path = line.strip_prefix("/pin").unwrap_or_default().trim();
            if path.is_empty() {
                eprintln!("usage: /pin <path>");
                continue;
            }
            match app.pin_project_file(path) {
                Ok(message) => println!("{message}"),
                Err(error) => eprintln!("pin failed: {error}"),
            }
            continue;
        }

        if line == "/unpin" || line.starts_with("/unpin ") {
            let path = line.strip_prefix("/unpin").unwrap_or_default().trim();
            if path.is_empty() {
                eprintln!("usage: /unpin <path>");
                continue;
            }
            match app.unpin_project_file(path) {
                Ok(message) => println!("{message}"),
                Err(error) => eprintln!("unpin failed: {error}"),
            }
            continue;
        }

        if line == "/compact" || line.starts_with("/compact ") {
            let instructions = line
                .strip_prefix("/compact")
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match app.compact_session(session, instructions).await {
                Ok(outcome) => {
                    println!(
                        "compacted session context ({} entries summarized)",
                        outcome.entries_summarized
                    );
                    println!("{}", outcome.summary);
                }
                Err(error) => eprintln!("compact failed: {error}"),
            }
            continue;
        }

        if line == "/fork" || line.starts_with("/fork ") {
            let raw = line.strip_prefix("/fork").unwrap_or_default().trim();
            let (entry_index, title) = if raw == "--at" {
                eprintln!("usage: /fork [--at <message>] [title]");
                continue;
            } else if let Some(rest) = raw.strip_prefix("--at ") {
                let rest = rest.trim();
                let (number, title) = match rest.split_once(char::is_whitespace) {
                    Some((number, title)) => (
                        number,
                        Some(title.trim().to_string()).filter(|title| !title.is_empty()),
                    ),
                    None => (rest, None),
                };
                match number.parse::<usize>() {
                    Ok(number) if number > 0 => (Some(number - 1), title),
                    _ => {
                        eprintln!("usage: /fork [--at <message>] [title]");
                        continue;
                    }
                }
            } else {
                (None, (!raw.is_empty()).then(|| raw.to_string()))
            };
            let parent = session.meta.display_name();
            let result = match entry_index {
                Some(entry_index) => app.fork_session_at(session, entry_index, title.as_deref()),
                None => app.fork_session(session, title.as_deref()),
            };
            match result {
                Ok(forked) => {
                    println!(
                        "forked session {} ({}) from {parent}",
                        forked.meta.id,
                        forked.meta.display_name()
                    );
                    *session = forked;
                }
                Err(error) => eprintln!("fork failed: {error}"),
            }
            continue;
        }

        match line {
            "/quit" | "/exit" => break,
            "/help" => print_help(),
            "/session" => println!(
                "session: {} ({})",
                session.meta.id,
                session.meta.title.as_deref().unwrap_or("untitled")
            ),
            "/sessions" => list_sessions(app)?,
            "/new" => {
                *session = app.new_session()?;
                println!("started session: {}", session.meta.id);
            }
            _ => {
                let mut ui = CliUi;
                match app.run_turn(session, line, &mut ui).await {
                    Ok(outcome) => {
                        println!();
                        report_usage(&outcome);
                    }
                    Err(error) => eprintln!("\nerror: {error}"),
                }
            }
        }
    }

    println!("bye");
    Ok(())
}

fn print_help() {
    println!(
        "\
Commands:
  Chat
    /help                 show this help
    /reload               rescan instruction files and skills
    /init                 create a starter AGENTS.md
    /pin <path>           include a repository file in project instructions
    /unpin <path>         remove a pinned repository file
    /login [provider]     log in to a provider
    /logout [provider]    remove a stored credential

  Sessions
    /session              show the current session id and title
    /sessions             list sessions for this project
    /new                  start a new session
    /resume [id]          restore a session by id/prefix, or list sessions
    /rename <title>       set the session title
    /export [path]        export the session as JSON
    /import <path>        import an archive as a new session
    /fork [title]         fork at the latest message
    /fork --at <n> [title] fork through message n
    /compact [instructions] summarize active context into a note

  App
    /exit, /quit          exit Hilo

Provider IDs: {}

Everything else is sent to the agent.",
        provider_ids()
    );
}

fn report_usage(outcome: &crate::agent::TurnOutcome) {
    let usage = if outcome.total_usage.input_tokens.is_some()
        || outcome.total_usage.output_tokens.is_some()
    {
        &outcome.total_usage
    } else {
        &outcome.usage
    };
    if outcome.tool_calls > 0 || usage.input_tokens.is_some() || usage.output_tokens.is_some() {
        let input = usage
            .input_tokens
            .map_or_else(|| "?".to_string(), |value| value.to_string());
        let output = usage
            .output_tokens
            .map_or_else(|| "?".to_string(), |value| value.to_string());
        eprintln!(
            "[tools: {} | tokens: {} in / {} out | time: {:.1}s]",
            outcome.tool_calls,
            input,
            output,
            outcome.elapsed.as_secs_f64()
        );
    }
}

/// Terminal presentation for an interactive run.
struct CliUi;

#[async_trait]
impl AgentUi for CliUi {
    fn on_reasoning(&mut self, text: &str) {
        print!("\x1b[2m{text}\x1b[0m");
        let _ = io::stdout().flush();
    }

    fn on_text(&mut self, text: &str) {
        print!("{text}");
        let _ = io::stdout().flush();
    }

    fn on_tool_start(&mut self, call: &ToolCall, scope: ToolScope) {
        let indent = "  ".repeat(scope.depth);
        eprintln!(
            "\n{indent}⚙ {}({})",
            call.name,
            compact(&call.arguments.to_string())
        );
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome, _scope: ToolScope) {
        let status = if outcome.is_error { "✗" } else { "✓" };
        if outcome.is_error {
            let preview = first_line(&outcome.content);
            eprintln!("{status} {}: {}", call.name, preview);
        } else {
            eprintln!("{status} {}", call.name);
        }
    }

    async fn approve(&mut self, request: &ApprovalRequest) -> crate::permission::ApprovalDecision {
        eprintln!("\n⚠ approval required: {}", request.summary);
        print!("Approve? [y/N/a=always this session/p=always save] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        if io::stdin().read_line(&mut answer).is_err() {
            return crate::permission::ApprovalDecision::Reject;
        }
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => crate::permission::ApprovalDecision::Allow,
            "a" | "always" => crate::permission::ApprovalDecision::AlwaysAllow,
            "p" | "persist" | "save" => crate::permission::ApprovalDecision::AlwaysAllowPersistent,
            _ => crate::permission::ApprovalDecision::Reject,
        }
    }

    async fn ask_user(&mut self, request: &QuestionRequest) -> Option<QuestionResponse> {
        ask_user_cli(request)
    }
}

fn ask_user_cli(request: &QuestionRequest) -> Option<QuestionResponse> {
    let mut answers = Vec::with_capacity(request.questions.len());
    for question in &request.questions {
        eprintln!("\n? {}", question.question);
        if question.multi_select {
            eprintln!("  (select one or more)");
        }
        for (index, option) in question.options.iter().enumerate() {
            match &option.description {
                Some(description) if !description.is_empty() => {
                    eprintln!("  {}. {} — {}", index + 1, option.label, description)
                }
                _ => eprintln!("  {}. {}", index + 1, option.label),
            }
        }
        let answer = loop {
            let prompt = if question.multi_select {
                if question.allow_custom {
                    "Select 1-N (comma-separated) or type a custom answer [empty cancels]: "
                } else {
                    "Select 1-N (comma-separated) [empty cancels]: "
                }
            } else if question.allow_custom {
                "Select 1-N or type a custom answer [empty cancels]: "
            } else {
                "Select 1-N [empty cancels]: "
            };
            print!("{prompt}");
            let _ = io::stdout().flush();
            let line = read_cli_line()?;
            if line.is_empty() {
                return None;
            }
            if question.multi_select {
                if let Some(indices) = parse_multi_selection(&line, question.options.len()) {
                    let selected = indices
                        .into_iter()
                        .map(|index| question.options[index].label.clone())
                        .collect();
                    let custom = if question.allow_custom {
                        print!("Optional follow-up (leave blank for none): ");
                        let _ = io::stdout().flush();
                        let follow_up = read_cli_line()?;
                        (!follow_up.trim().is_empty()).then(|| follow_up.trim().to_string())
                    } else {
                        None
                    };
                    break QuestionAnswer {
                        header: question.header.clone(),
                        question: question.question.clone(),
                        selected,
                        custom,
                    };
                }
                if question.allow_custom {
                    break QuestionAnswer {
                        header: question.header.clone(),
                        question: question.question.clone(),
                        selected: Vec::new(),
                        custom: Some(line),
                    };
                }
                eprintln!(
                    "invalid selection; enter numbers from 1 to {}",
                    question.options.len()
                );
            } else {
                if let Some(label) = parse_single_selection(&line, question) {
                    break QuestionAnswer {
                        header: question.header.clone(),
                        question: question.question.clone(),
                        selected: vec![label],
                        custom: None,
                    };
                }
                if question.allow_custom {
                    break QuestionAnswer {
                        header: question.header.clone(),
                        question: question.question.clone(),
                        selected: Vec::new(),
                        custom: Some(line),
                    };
                }
                eprintln!(
                    "invalid selection; enter a number from 1 to {}",
                    question.options.len()
                );
            }
        };
        answers.push(answer);
    }
    Some(QuestionResponse { answers })
}

fn read_cli_line() -> Option<String> {
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end_matches(['\r', '\n']).trim().to_string()),
    }
}

fn parse_single_selection(line: &str, question: &UserQuestion) -> Option<String> {
    if let Ok(number) = line.parse::<usize>()
        && (1..=question.options.len()).contains(&number)
    {
        return Some(question.options[number - 1].label.clone());
    }
    question
        .options
        .iter()
        .find(|option| option.label.eq_ignore_ascii_case(line))
        .map(|option| option.label.clone())
}

fn parse_multi_selection(line: &str, option_count: usize) -> Option<Vec<usize>> {
    let mut indices = Vec::new();
    for token in line.split(|character: char| character == ',' || character.is_whitespace()) {
        if token.is_empty() {
            continue;
        }
        let number = token.parse::<usize>().ok()?;
        if !(1..=option_count).contains(&number) {
            return None;
        }
        let index = number - 1;
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    (!indices.is_empty()).then_some(indices)
}

fn compact(text: &str) -> String {
    if text.chars().count() > 120 {
        let short: String = text.chars().take(120).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    compact(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::QuestionOption;

    fn question() -> UserQuestion {
        UserQuestion {
            header: "Database".into(),
            question: "Which database?".into(),
            options: vec![
                QuestionOption {
                    label: "SQLite".into(),
                    description: None,
                },
                QuestionOption {
                    label: "PostgreSQL".into(),
                    description: None,
                },
            ],
            multi_select: false,
            allow_custom: true,
        }
    }

    #[test]
    fn cli_parses_single_by_number_or_label() {
        let question = question();
        assert_eq!(
            parse_single_selection("1", &question).as_deref(),
            Some("SQLite")
        );
        assert_eq!(
            parse_single_selection("postgresql", &question).as_deref(),
            Some("PostgreSQL")
        );
        assert_eq!(parse_single_selection("MySQL", &question), None);
    }

    #[test]
    fn cli_parses_multi_selections_and_rejects_invalid_tokens() {
        assert_eq!(parse_multi_selection("2, 1 2", 3), Some(vec![1, 0]));
        assert_eq!(parse_multi_selection("1, 4", 3), None);
        assert_eq!(parse_multi_selection("", 3), None);
        assert_eq!(parse_multi_selection("custom answer", 3), None);
    }
}
