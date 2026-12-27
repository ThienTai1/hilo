//! Interactive line-based chat loop.

use super::auth::{CliAuthInteraction, logout_provider};
use super::commands::list_sessions;
use super::ui::{CliUi, print_help, report_usage};
use super::*;

pub(super) async fn interactive(app: &App, session: &mut Session) -> Result<()> {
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
