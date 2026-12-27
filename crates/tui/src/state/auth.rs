//! Authentication prompts and question flow state.

use super::*;

impl TuiState {
    pub fn open_question(
        &mut self,
        request: QuestionRequest,
        respond: oneshot::Sender<Option<QuestionResponse>>,
    ) {
        self.question = Some(PendingQuestion::new(request, respond));
        self.palette_dismissed = true;
    }

    pub fn close_question(&mut self, request_id: &str) {
        if self
            .question
            .as_ref()
            .is_some_and(|pending| pending.request.id == request_id)
        {
            self.question = None;
        }
    }

    pub fn open_auth_prompt(
        &mut self,
        prompt: AuthPrompt,
        respond: oneshot::Sender<hilo_core::Result<String>>,
    ) {
        let selected = match &prompt {
            AuthPrompt::Select {
                options, default, ..
            } => default
                .as_deref()
                .and_then(|default| options.iter().position(|option| option.id == default))
                .unwrap_or(0),
            _ => 0,
        };
        self.auth_prompt = Some(PendingAuthPrompt {
            prompt,
            input: String::new(),
            selected,
            respond,
        });
    }

    pub fn auth_finished(&mut self, result: hilo_core::Result<LoginOutcome>) {
        self.auth_busy = false;
        match result {
            Ok(outcome) => {
                self.status = format!("logged in to {}", outcome.name);
            }
            Err(error) => {
                self.status = format!("login failed: {error}");
                self.entries.push(TranscriptEntry::new(
                    Speaker::Error,
                    format!("login failed: {error}"),
                ));
            }
        }
    }

    pub fn update_finished(&mut self, result: hilo_core::Result<hilo_core::update::UpdateOutcome>) {
        self.update_busy = false;
        match result {
            Ok(outcome) => {
                let message = if let Some(tag) = outcome.release_tag.as_deref() {
                    format!(
                        "updated Hilo to release {tag} at {}",
                        outcome.binary.display()
                    )
                } else {
                    match (outcome.changed, outcome.short_commit()) {
                        (true, Some(commit)) => format!(
                            "updated Hilo to {commit} and rebuilt {}",
                            outcome.binary.display()
                        ),
                        (false, Some(commit)) => format!(
                            "Hilo is already up to date ({commit}); rebuilt {}",
                            outcome.binary.display()
                        ),
                        (_, None) => format!("rebuilt Hilo at {}", outcome.binary.display()),
                    }
                };
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, message));
            }
            Err(error) => {
                let message = error.to_string();
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, message));
            }
        }
    }

    pub fn logout_finished(&mut self, result: hilo_core::Result<(String, bool)>) {
        match result {
            Ok((provider, true)) => {
                self.status = format!("logged out of {provider}");
                self.entries.push(TranscriptEntry::new(
                    Speaker::System,
                    format!("Logged out of {provider}"),
                ));
            }
            Ok((provider, false)) => {
                self.status = format!("{provider} had no stored credential");
            }
            Err(error) => {
                self.status = format!("logout failed: {error}");
                self.entries
                    .push(TranscriptEntry::new(Speaker::Error, error.to_string()));
            }
        }
    }

    pub fn auth_event(&mut self, event: AuthEvent) {
        match event {
            AuthEvent::Url { url, instructions } => {
                let mut text = String::new();
                if let Some(instructions) = instructions {
                    text.push_str(&instructions);
                    text.push('\n');
                }
                text.push_str(&url);
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, text));
                self.status = "complete sign-in in your browser".to_string();
            }
            AuthEvent::DeviceCode {
                user_code,
                verification_uri,
                expires_in_seconds,
                ..
            } => {
                let mut text = format!("Open {verification_uri} and enter code: {user_code}");
                if let Some(seconds) = expires_in_seconds {
                    text.push_str(&format!("\nCode expires in {seconds} seconds."));
                }
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, text));
                self.status = "waiting for device authorization".to_string();
            }
            AuthEvent::Progress(message) => self.status = message,
            AuthEvent::Info(message) => {
                self.status = message.clone();
                self.entries
                    .push(TranscriptEntry::new(Speaker::System, message));
            }
        }
    }
}
