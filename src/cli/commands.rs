//! Top-level CLI dispatch, session selection, trace, and saved-session commands.

use super::auth::run_auth;
use super::chat::interactive;
use super::ui::report_usage;
use super::*;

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

    if let Some(trace_path) = app.init_trace(cli.trace, cli.trace_file.clone())?
        && (cli.trace || cli.trace_file.is_some())
    {
        eprintln!("trace: {}", trace_path.display());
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
    if cli.gui {
        return hilo_gui::run(app, session);
    }

    interactive(&app, &mut session).await
}

pub(super) fn select_session(app: &App, cli: &Cli) -> Result<Session> {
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

pub(super) fn list_sessions(app: &App) -> Result<()> {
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
