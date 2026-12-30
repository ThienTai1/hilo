//! Top-level CLI dispatch, session selection, trace, and saved-session commands.

use std::io::IsTerminal;

use hilo_desktop::{DesktopBackend, PermissionKind, PermissionRequest, Permissions, SystemDesktop};

use super::auth::run_auth;
use super::chat::interactive;
use super::ui::report_usage;
use super::*;

pub async fn run(cli: Cli) -> Result<()> {
    if let Some(Command::Auth { command }) = &cli.command {
        return run_auth(command.clone()).await;
    }
    if let Some(Command::Desktop { command }) = &cli.command {
        return run_desktop_command(command.clone()).await;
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
        session,
        event,
        level,
        no_color,
    }) = &cli.command
    {
        let trace_path = cli.trace_file.clone().unwrap_or_else(|| app.trace_path());
        let filter = TraceFilter::new(session.as_deref(), event.as_deref(), level.as_deref())?;
        return run_trace_command(
            &trace_path,
            *json,
            *last,
            *follow,
            *path,
            &filter,
            *no_color,
        )
        .await;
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
    let gui_available = hilo_app::gui_available();
    let interactive_terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if cli.gui && !gui_available {
        eprintln!(
            "GUI unavailable in this environment (no display, SSH session, or HILO_NO_GUI is set); \
             falling back to the terminal interface"
        );
    }
    if gui_available {
        return hilo_app::run(app, session);
    }
    if interactive_terminal {
        return hilo_tui::run(app, session).await;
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

async fn run_desktop_command(command: DesktopCommand) -> Result<()> {
    match command {
        DesktopCommand::Permissions {
            request,
            open_settings,
        } => {
            let backend = SystemDesktop::new();
            let permissions = if request {
                let request = backend
                    .request_permissions()
                    .await
                    .map_err(|error| HiloError::Config(error.to_string()))?;
                print_desktop_permission_request(request);
                request.permissions
            } else {
                let permissions = backend
                    .permissions()
                    .await
                    .map_err(|error| HiloError::Config(error.to_string()))?;
                print_desktop_permissions(permissions);
                permissions
            };
            if open_settings {
                let mut opened = false;
                if !permissions.accessibility {
                    hilo_desktop::open_permission_settings(PermissionKind::Accessibility)
                        .map_err(|error| HiloError::Config(error.to_string()))?;
                    opened = true;
                }
                if !permissions.screen_recording {
                    hilo_desktop::open_permission_settings(PermissionKind::ScreenRecording)
                        .map_err(|error| HiloError::Config(error.to_string()))?;
                    opened = true;
                }
                if opened {
                    println!("Opened System Settings for missing desktop permissions.");
                } else {
                    println!("All required desktop permissions are already granted.");
                }
            } else if !permissions.accessibility || !permissions.screen_recording {
                println!(
                    "Run `hilo desktop permissions --request` to trigger missing macOS prompts, \
                     or `--open-settings` to open the relevant Privacy & Security panes."
                );
            }
            Ok(())
        }
    }
}

fn print_desktop_permissions(permissions: Permissions) {
    let status = |granted: bool| if granted { "granted" } else { "NOT granted" };
    println!("Accessibility: {}", status(permissions.accessibility));
    println!("Screen Recording: {}", status(permissions.screen_recording));
}

fn print_desktop_permission_request(request: PermissionRequest) {
    print_desktop_permissions(request.permissions);
    if !request.accessibility_prompted && !request.screen_recording_prompted {
        println!("All required desktop permissions are already granted; no prompts were shown.");
        return;
    }
    if request.accessibility_prompted {
        println!(
            "Accessibility: macOS prompt requested. Enable the terminal or app running Hilo in \
             System Settings > Privacy & Security > Accessibility, then retry."
        );
    }
    if request.screen_recording_prompted {
        println!(
            "Screen Recording: macOS prompt requested. Enable the terminal or app running Hilo \
             in System Settings > Privacy & Security > Screen Recording, then retry. macOS may \
             require restarting Hilo/terminal before screenshots work."
        );
    }
    println!(
        "Previously denied permissions are not re-prompted; enable them manually in System \
         Settings > Privacy & Security. If no prompt appeared, try `--open-settings`."
    );
}

struct TraceFilter {
    session: Option<String>,
    event: Option<String>,
    min_level: Option<u8>,
}

impl TraceFilter {
    fn new(session: Option<&str>, event: Option<&str>, level: Option<&str>) -> Result<Self> {
        let min_level = match level.map(str::trim).filter(|value| !value.is_empty()) {
            None => None,
            Some(raw) => Some(match raw.to_ascii_lowercase().as_str() {
                "debug" => 0,
                "info" => 1,
                "warn" | "warning" => 2,
                "error" => 3,
                _ => {
                    return Err(HiloError::Config(format!(
                        "unknown trace level '{raw}'; expected info, warn, or error"
                    )));
                }
            }),
        };
        Ok(Self {
            session: session
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            event: event
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            min_level,
        })
    }

    fn has_filters(&self) -> bool {
        self.session.is_some() || self.event.is_some() || self.min_level.is_some()
    }

    fn matches(&self, line: &str) -> bool {
        let Ok(serde_json::Value::Object(record)) = serde_json::from_str::<serde_json::Value>(line)
        else {
            return !self.has_filters();
        };
        if let Some(session) = &self.session
            && !record
                .get("session")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|value| value.starts_with(session))
        {
            return false;
        }
        if let Some(event) = &self.event
            && !record
                .get("event")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|value| value.starts_with(event))
        {
            return false;
        }
        if let Some(min_level) = self.min_level {
            let level = record
                .get("level")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("info");
            if trace_level_rank(level) < min_level {
                return false;
            }
        }
        true
    }
}

fn trace_level_rank(level: &str) -> u8 {
    match level.to_ascii_lowercase().as_str() {
        "debug" | "trace" => 0,
        "info" => 1,
        "warn" | "warning" => 2,
        "error" => 3,
        _ => 1,
    }
}

fn print_trace_line(line: &str, json: bool, color: bool) {
    if json {
        println!("{line}");
        return;
    }
    let formatted = crate::trace::format_line(line);
    if !color {
        println!("{formatted}");
        return;
    }
    let level = serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .and_then(|value| {
            value
                .get("level")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "info".to_string());
    let upper = level.to_ascii_uppercase();
    let code = match trace_level_rank(&level) {
        0 => "2",
        2 => "33",
        3 => "31",
        _ => "36",
    };
    let needle = format!(" {upper:<5} ");
    let styled = format!(" \x1b[{code}m{upper:<5}\x1b[0m ");
    println!("{}", formatted.replacen(&needle, &styled, 1));
}

async fn run_trace_command(
    path: &Path,
    json: bool,
    last: usize,
    follow: bool,
    print_path: bool,
    filter: &TraceFilter,
    no_color: bool,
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
    let color = !json && !no_color && std::io::stdout().is_terminal();
    let mut follower = crate::trace::TraceFollower::new(path);
    let mut first = true;
    loop {
        let lines = if first {
            first = false;
            if follow {
                // Position the follower before reading the backfill so records
                // appended during startup are not skipped.
                follower.seek_to_end()?;
            }
            crate::trace::tail_lines(path, last)?
        } else {
            follower.poll()?
        };
        for line in lines {
            if filter.matches(&line) {
                print_trace_line(&line, json, color);
            }
        }
        if !follow {
            return Ok(());
        }
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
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

#[cfg(test)]
mod tests {
    use super::TraceFilter;

    #[test]
    fn trace_filter_matches_session_event_and_level_filters() {
        let line = r#"{"ts":"2026-12-25T12:34:56.789Z","level":"warn","event":"tool.end","session":"sess-abcdef"}"#;

        assert!(TraceFilter::new(None, None, None).unwrap().matches(line));
        assert!(
            TraceFilter::new(Some("sess-abc"), None, None)
                .unwrap()
                .matches(line)
        );
        assert!(
            !TraceFilter::new(Some("other"), None, None)
                .unwrap()
                .matches(line)
        );
        assert!(
            TraceFilter::new(None, Some("tool"), None)
                .unwrap()
                .matches(line)
        );
        assert!(
            !TraceFilter::new(None, Some("assistant"), None)
                .unwrap()
                .matches(line)
        );
        assert!(
            TraceFilter::new(None, None, Some("warn"))
                .unwrap()
                .matches(line)
        );
        assert!(
            !TraceFilter::new(None, None, Some("error"))
                .unwrap()
                .matches(line)
        );
        assert!(TraceFilter::new(None, None, Some("bogus")).is_err());
    }
}
