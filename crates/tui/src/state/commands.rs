//! Command submission, copying, and recent transcript helpers.

use super::*;

impl TuiState {
    /// Latest assistant response: the in-flight stream when present, otherwise
    /// the most recent completed assistant entry.
    pub fn latest_assistant_text(&self) -> Option<String> {
        if !self.streaming.trim().is_empty() {
            return Some(self.streaming.clone());
        }
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.speaker == Speaker::Assistant && !entry.text.trim().is_empty())
            .map(|entry| entry.text.clone())
    }

    /// Resolve `/copy [entry-number | code [n]]`: no argument copies the
    /// latest assistant reply; `code [n]` copies the latest (or nth newest)
    /// fenced code block; a 1-based number copies that visible transcript
    /// entry.
    pub(super) fn copy_command(&mut self, argument: Option<&str>) -> Action {
        let argument = argument.map(str::trim).filter(|value| !value.is_empty());
        match argument {
            None if self.selected_entries.is_some() => match self.selected_text() {
                Some(text) => Action::Copy(text),
                None => {
                    self.status = "selected transcript entries have no text".into();
                    Action::None
                }
            },
            None | Some("last") => match self.latest_assistant_text() {
                Some(text) => Action::Copy(text),
                None => {
                    self.status = "nothing to copy".into();
                    Action::None
                }
            },
            Some("code" | "block") => self.copy_code_block_command(None),
            Some(raw) if raw.starts_with("code ") || raw.starts_with("block ") => {
                let rest = raw
                    .split_once(' ')
                    .map(|(_, rest)| rest.trim())
                    .unwrap_or("");
                if rest.is_empty() {
                    self.copy_code_block_command(None)
                } else {
                    self.copy_code_block_command(Some(rest))
                }
            }
            Some(raw) => match raw.parse::<usize>() {
                Ok(number) if number > 0 => match self.entries.get(number - 1) {
                    Some(entry) if !entry.text.trim().is_empty() => {
                        Action::Copy(entry.text.clone())
                    }
                    Some(_) => {
                        self.status = format!("entry {number} has no text to copy");
                        Action::None
                    }
                    None => {
                        self.status = format!(
                            "entry {number} is out of range; transcript has {} entries",
                            self.entries.len()
                        );
                        Action::None
                    }
                },
                _ => {
                    self.status = "usage: /copy [entry-number | code [n]]".into();
                    Action::None
                }
            },
        }
    }

    /// Copy the newest fenced code block (or the nth newest when `index` is
    /// given) from the transcript or the in-progress stream.
    pub(super) fn copy_code_block_command(&mut self, index: Option<&str>) -> Action {
        let which = match index {
            None => 1usize,
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(value) if value > 0 => value,
                _ => {
                    self.status = "usage: /copy code [n]".into();
                    return Action::None;
                }
            },
        };
        let mut blocks = Vec::new();
        for entry in &self.entries {
            if matches!(entry.speaker, Speaker::Assistant | Speaker::System) {
                blocks.extend(extract_fenced_code_blocks(&entry.text));
            }
        }
        if !self.streaming.trim().is_empty() {
            blocks.extend(extract_fenced_code_blocks(&self.streaming));
        }
        if blocks.is_empty() {
            self.status = "no fenced code block in transcript".into();
            return Action::None;
        }
        if which > blocks.len() {
            self.status = format!(
                "code block {which} is out of range; transcript has {} code block(s)",
                blocks.len()
            );
            return Action::None;
        }
        let block = blocks[blocks.len() - which].clone();
        self.status = format!("copying code block {which} of {}…", blocks.len());
        Action::Copy(block)
    }

    pub(super) fn toggle_reasoning(&mut self) {
        self.show_reasoning = !self.show_reasoning;
        self.status = format!(
            "reasoning {}",
            if self.show_reasoning { "on" } else { "off" }
        );
    }

    pub(super) fn submit_or_command(&mut self) -> Action {
        let expanded = self.expand_pastes(&self.input);
        let prompt = expanded.trim().to_string();
        if prompt.is_empty() {
            return Action::None;
        }
        self.input.clear();
        self.cursor = 0;
        self.paste_chunks.clear();
        self.clear_composer_undo();
        self.reset_history_nav();
        self.cancel_armed = false;
        self.cancel_tool_armed = false;
        if let Some(rest) = prompt.strip_prefix('/') {
            let rest = rest.trim();
            let (name, argument) = match rest.split_once(char::is_whitespace) {
                Some((name, argument)) => (name, argument.trim()),
                None => (rest, ""),
            };
            let argument = (!argument.is_empty()).then(|| argument.to_string());
            match name {
                "help" | "h" | "?" => {
                    self.help_open = true;
                    self.help_scroll = 0;
                    self.palette_dismissed = true;
                    return Action::None;
                }
                "status" | "metrics" => {
                    if argument.is_some() {
                        self.status = "usage: /status".into();
                        return Action::None;
                    }
                    self.status_open = true;
                    self.status_scroll = 0;
                    self.palette_dismissed = true;
                    self.cancel_armed = false;
                    self.cancel_tool_armed = false;
                    return Action::None;
                }
                "settings" | "config" => {
                    self.settings.open = true;
                    return Action::None;
                }
                "find" => {
                    match argument {
                        Some(query) => self.apply_search(&query),
                        None => self.open_search(),
                    }
                    return Action::None;
                }
                "clear" => {
                    self.entries.clear();
                    self.transcript_cache.borrow_mut().invalidate();
                    return Action::None;
                }
                "reasoning" | "think" => {
                    self.toggle_reasoning();
                    return Action::None;
                }
                "login" => return Action::Login(argument),
                "logout" => return Action::Logout(argument),
                "quit" => return Action::Quit,
                "new" => return Action::NewSession,
                "sessions" => {
                    return match argument {
                        Some(query) => Action::SearchSessions(query),
                        None => Action::OpenSessions,
                    };
                }
                "resume" => {
                    return match argument {
                        Some(id) => Action::ResumeSession(id),
                        None => Action::OpenSessions,
                    };
                }
                "rename" => {
                    let Some(title) = argument else {
                        self.open_rename(None);
                        return Action::None;
                    };
                    return Action::RenameSession(title);
                }
                "export" => return Action::ExportSession(argument.unwrap_or_default()),
                "compact" => return Action::Compact(argument),
                "copy" => return self.copy_command(argument.as_deref()),
                "skills" => {
                    if argument.is_none() {
                        self.resource_skills_tab = true;
                        self.resource_filter.clear();
                        self.mcp_selected = 0;
                        return Action::McpCatalog;
                    }
                    // With arguments, submit `/skills <name> [request]` so the
                    // core expands the discovered skill for this turn.
                }
                "git" => {
                    if argument.is_some() {
                        self.status = "usage: /git".into();
                        return Action::None;
                    }
                    return Action::OpenGit;
                }
                "permissions" | "perms" => {
                    if argument.is_some() {
                        self.status = "usage: /permissions".into();
                        return Action::None;
                    }
                    return Action::OpenPermissions;
                }
                "diff" => {
                    let entry = if let Some(raw) = argument.as_deref() {
                        match raw.parse::<usize>() {
                            Ok(number) if number > 0 => number - 1,
                            _ => {
                                self.status = "usage: /diff [entry-number]".into();
                                return Action::None;
                            }
                        }
                    } else if let Some(index) = self
                        .entries
                        .iter()
                        .rposition(|entry| entry.ui_detail.is_some())
                    {
                        index
                    } else {
                        self.status = "no diff available in this transcript".into();
                        return Action::None;
                    };
                    if self
                        .entries
                        .get(entry)
                        .is_some_and(|item| item.ui_detail.is_some())
                    {
                        self.diff_entry = Some(entry);
                        self.diff_scroll = 0;
                    } else {
                        self.status = format!("entry {} has no diff", entry + 1);
                    }
                    return Action::None;
                }
                "mcp" => {
                    self.resource_skills_tab = false;
                    self.resource_filter.clear();
                    let Some(argument) = argument else {
                        return Action::McpCatalog;
                    };
                    let mut parts = argument.splitn(2, char::is_whitespace);
                    let verb = parts.next().unwrap_or_default();
                    let tool = parts.next().unwrap_or_default().trim();
                    if verb == "import-codex" && tool.is_empty() {
                        return Action::McpImportCodex;
                    }
                    if verb == "setup" && !tool.is_empty() {
                        return Action::McpSetup(tool.to_owned());
                    }
                    if tool.is_empty() || !matches!(verb, "on" | "off") {
                        self.status =
                            "usage: /mcp [on|off <server__tool> | setup <service> | import-codex]"
                                .into();
                        return Action::None;
                    }
                    return Action::McpToggle {
                        name: tool.to_string(),
                        enabled: verb == "on",
                    };
                }
                "reload" => {
                    if argument.is_some() {
                        self.status = "usage: /reload".into();
                        return Action::None;
                    }
                    return Action::ReloadResources;
                }
                "init" => {
                    if argument.is_some() {
                        self.status = "usage: /init".into();
                        return Action::None;
                    }
                    return Action::InitInstructions;
                }
                "pin" => {
                    let Some(path) = argument else {
                        self.status = "usage: /pin <path>".into();
                        return Action::None;
                    };
                    return Action::PinFile(path);
                }
                "unpin" => {
                    let Some(path) = argument else {
                        self.status = "usage: /unpin <path>".into();
                        return Action::None;
                    };
                    return Action::UnpinFile(path);
                }
                "update" => {
                    if argument.is_some() {
                        self.status = "usage: /update".into();
                        return Action::None;
                    }
                    return Action::Update;
                }
                "undo" => {
                    if argument.is_some() {
                        self.status = "usage: /undo".into();
                        return Action::None;
                    }
                    return Action::Undo;
                }
                "cd" => return Action::ChangeDirectory(argument),
                "fork" => {
                    let Some(raw) = argument else {
                        return Action::OpenForkPicker;
                    };
                    let raw = raw.trim();
                    if raw == "--at" {
                        self.status = "usage: /fork [--at <message>] [title]".into();
                        return Action::None;
                    }
                    if let Some(rest) = raw.strip_prefix("--at ") {
                        let rest = rest.trim();
                        let (number, title) = match rest.split_once(char::is_whitespace) {
                            Some((number, title)) => (
                                number,
                                Some(title.trim().to_string()).filter(|title| !title.is_empty()),
                            ),
                            None => (rest, None),
                        };
                        match number.parse::<usize>() {
                            Ok(number) if number > 0 => {
                                return Action::ForkSessionAt {
                                    entry_index: number - 1,
                                    title,
                                };
                            }
                            _ => {
                                self.status = "usage: /fork [--at <message>] [title]".into();
                                return Action::None;
                            }
                        }
                    }
                    return Action::ForkSession(Some(raw.to_string()));
                }
                "import" => {
                    let Some(path) = argument else {
                        self.status = "usage: /import <path>".to_string();
                        return Action::None;
                    };
                    return Action::ImportSession(path);
                }
                "model" | "m" => {
                    if let Some(name) = argument {
                        return Action::SwitchModel(name);
                    }
                    self.model_picker_selected = self
                        .endpoints
                        .iter()
                        .position(|endpoint| endpoint.name == self.endpoint)
                        .unwrap_or(0);
                    self.model_picker_open = true;
                    self.models_loading = true;
                    self.models_error = None;
                    return Action::LoadModels(self.endpoint.clone());
                }
                "server" | "ollama" => {
                    let Some(arg) = argument else {
                        self.model_picker_selected = self
                            .endpoints
                            .iter()
                            .position(|endpoint| endpoint.name == self.endpoint)
                            .unwrap_or(0);
                        self.model_picker_open = true;
                        self.models_loading = true;
                        self.models_error = None;
                        return Action::LoadModels(self.endpoint.clone());
                    };
                    let mut parts = arg.split_whitespace();
                    match (parts.next(), parts.next(), parts.next()) {
                        (Some("add"), Some(name), Some(base_url)) if parts.next().is_none() => {
                            return Action::AddOllamaServer {
                                name: name.to_string(),
                                base_url: base_url.to_string(),
                            };
                        }
                        (Some("rm" | "remove"), Some(name), None) => {
                            return Action::RemoveEndpoint(name.to_string());
                        }
                        _ => {
                            self.status =
                                "usage: /server add <name> <ip-or-url> | /server rm <name>"
                                    .to_string();
                            return Action::None;
                        }
                    }
                }
                "tasks" => {
                    if argument.is_some() {
                        self.status = "usage: /tasks".to_string();
                        return Action::None;
                    }
                    self.tasks_open = true;
                    self.tasks_selected = 0;
                    self.palette_dismissed = true;
                    self.cancel_armed = false;
                    self.cancel_tool_armed = false;
                    return Action::OpenTasks;
                }
                "subagent" | "sub" => {
                    let Some(arg) = argument else {
                        self.status =
                            "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                        return Action::None;
                    };
                    let mut trimmed = arg.trim();
                    let mut background = false;
                    loop {
                        if let Some(rest) = trimmed.strip_prefix("--bg ") {
                            background = true;
                            trimmed = rest.trim_start();
                            continue;
                        }
                        if let Some(rest) = trimmed.strip_prefix("-b ") {
                            background = true;
                            trimmed = rest.trim_start();
                            continue;
                        }
                        break;
                    }
                    let (endpoint, model, prompt) = if let Some(rest) = trimmed.strip_prefix('@') {
                        let mut parts = rest.splitn(2, char::is_whitespace);
                        let target = parts.next().unwrap_or_default().trim();
                        let prompt = parts.next().unwrap_or_default().trim();
                        if target.is_empty() || prompt.is_empty() {
                            self.status =
                                "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                            return Action::None;
                        }
                        let (endpoint, model) = match target.split_once('/') {
                            Some((endpoint, model)) if !endpoint.is_empty() => (
                                Some(endpoint.to_string()),
                                (!model.is_empty()).then(|| model.to_string()),
                            ),
                            _ => (Some(target.to_string()), None),
                        };
                        (endpoint, model, prompt.to_string())
                    } else {
                        if trimmed.is_empty() {
                            self.status =
                                "usage: /subagent [--bg] [@endpoint[/model]] <prompt>".to_string();
                            return Action::None;
                        }
                        (None, None, trimmed.to_string())
                    };
                    self.record_prompt_history(&format!("/subagent {}", arg.trim()));
                    self.push_user(format!("/subagent {}", arg.trim()));
                    if background {
                        self.status = "starting background subagent…".into();
                    } else {
                        self.running = true;
                        self.status = "subagent working…".into();
                        self.turn_usage = TokenUsage::default();
                        self.turn_tool_calls = 0;
                        self.turn_started = Some(Instant::now());
                        self.turn_elapsed = None;
                    }
                    return Action::RunSubagent {
                        prompt,
                        endpoint,
                        model,
                        background,
                    };
                }
                _ => {}
            }
        }
        self.record_prompt_history(&prompt);
        self.push_user(prompt.clone());
        self.running = true;
        self.status = "working…".into();
        self.turn_usage = TokenUsage::default();
        self.turn_started = Some(Instant::now());
        self.turn_elapsed = None;
        self.turn_tool_calls = 0;
        Action::Submit(prompt)
    }
}
