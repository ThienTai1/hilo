//! Provider authentication commands and CLI auth interaction.

use async_trait::async_trait;

use super::*;

pub(super) async fn run_auth(command: AuthCommand) -> Result<()> {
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

pub(super) async fn logout_provider(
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

pub(super) fn print_auth_status(manager: &AuthManager, provider: Option<&str>) -> Result<()> {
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

pub(super) fn provider_ids() -> String {
    PROVIDERS
        .iter()
        .map(|spec| spec.id)
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) struct CliAuthInteraction {
    allow_browser: bool,
}

impl CliAuthInteraction {
    pub(super) fn new(allow_browser: bool) -> Self {
        Self { allow_browser }
    }
}

pub(super) fn read_prompt_line(message: &str) -> Result<String> {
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
