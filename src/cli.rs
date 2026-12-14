use std::{
    io::{self, Write},
    path::PathBuf,
};

use async_trait::async_trait;
use clap::Parser;

use crate::agent::{AgentUi, NonInteractiveUi};
use crate::app::App;
use crate::error::Result;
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
}

pub async fn run(cli: Cli) -> Result<()> {
    let app = App::bootstrap(
        cli.project.clone(),
        cli.config.clone(),
        cli.endpoint.clone(),
    )?;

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
        return crate::tui::run(app, session).await;
    }

    interactive(&app, &mut session).await
}

fn select_session(app: &App, cli: &Cli) -> Result<Session> {
    if let Some(id) = &cli.session {
        return app.load_session(id);
    }
    if cli.continue_latest {
        if let Some(session) = app.latest_session()? {
            return Ok(session);
        }
        eprintln!("no previous session for this project; starting a new one");
    }
    app.new_session()
}

fn list_sessions(app: &App) -> Result<()> {
    let sessions = app.sessions()?;
    if sessions.is_empty() {
        println!("No sessions for {}", app.project_dir.display());
        return Ok(());
    }
    for meta in sessions {
        let title = meta.title.unwrap_or_default();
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

        match line {
            "/quit" => break,
            "/help" => print_help(),
            "/session" => println!("session: {}", session.meta.id),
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
  /help       show this help
  /session    show the current session id
  /sessions   list sessions for this project
  /new        start a new session
  /exit       quit

Everything else is sent to the agent."
    );
}

fn report_usage(outcome: &crate::agent::TurnOutcome) {
    if outcome.tool_calls > 0
        || outcome.usage.input_tokens.is_some()
        || outcome.usage.output_tokens.is_some()
    {
        eprintln!(
            "[tools: {} | tokens: in {:?} / out {:?}]",
            outcome.tool_calls, outcome.usage.input_tokens, outcome.usage.output_tokens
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

    fn on_tool_start(&mut self, call: &ToolCall) {
        eprintln!(
            "\n⚙ {}({})",
            call.name,
            compact(&call.arguments.to_string())
        );
    }

    fn on_tool_result(&mut self, call: &ToolCall, outcome: &ToolOutcome) {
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
        print!("Approve? [y/N/a=always] ");
        let _ = io::stdout().flush();
        let mut answer = String::new();
        if io::stdin().read_line(&mut answer).is_err() {
            return crate::permission::ApprovalDecision::Reject;
        }
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => crate::permission::ApprovalDecision::Allow,
            "a" | "always" => crate::permission::ApprovalDecision::AlwaysAllow,
            _ => crate::permission::ApprovalDecision::Reject,
        }
    }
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
