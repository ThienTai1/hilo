//! Slash, mention, and directory suggestions and completion.

use super::*;

impl TuiState {
    pub fn palette_visible(&self) -> bool {
        !self.palette_dismissed && !self.suggestions().is_empty()
    }

    pub(super) fn accept_suggestion(&mut self, suggestion: &Suggestion) {
        self.record_composer_edit(None);
        self.input = suggestion.completion.clone();
        self.cursor = suggestion
            .cursor
            .unwrap_or_else(|| self.input.chars().count());
        self.palette_selected = 0;
        self.reset_history_nav();
    }
    pub fn palette_title(&self) -> &'static str {
        if self
            .suggestions()
            .first()
            .is_some_and(|suggestion| suggestion.kind == SuggestionKind::File)
        {
            " Files "
        } else {
            " Commands "
        }
    }

    pub fn suggestions(&self) -> Vec<Suggestion> {
        if self.settings.open
            || self.pending.is_some()
            || self.question.is_some()
            || self.auth_prompt.is_some()
            || self.session_picker_open
            || self.fork_picker_open
            || self.help_open
            || self.tasks_open
            || self.git_modal.is_some()
            || self.permissions_modal.is_some()
        {
            return Vec::new();
        }
        let text = self.input.trim_start();
        if let Some(rest) = text.strip_prefix('/') {
            return self.slash_suggestions(rest);
        }
        self.mention_suggestions()
    }

    pub(super) fn slash_suggestions(&self, rest: &str) -> Vec<Suggestion> {
        if let Some(prefix) = rest.strip_prefix("model ") {
            return self
                .endpoints
                .iter()
                .filter(|e| e.name.starts_with(prefix.trim()))
                .map(|e| Suggestion {
                    label: e.name.clone(),
                    completion: format!("/model {} ", e.name),
                    detail: format!("{}/{}", e.provider, e.model),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(prefix) = rest.strip_prefix("login ") {
            let typed = prefix.trim();
            let exact_argument = hilo_core::auth::canonical_provider(typed).is_some();
            return PROVIDERS
                .iter()
                .filter(|spec| {
                    spec.id.starts_with(typed)
                        || spec.aliases.iter().any(|alias| alias.starts_with(typed))
                })
                .map(|spec| Suggestion {
                    label: spec.id.to_string(),
                    completion: if exact_argument {
                        format!("/login {typed} ")
                    } else {
                        format!("/login {} ", spec.id)
                    },
                    detail: spec.name.to_string(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(prefix) = rest.strip_prefix("logout ") {
            let typed = prefix.trim();
            let exact_argument = hilo_core::auth::canonical_provider(typed).is_some();
            return PROVIDERS
                .iter()
                .filter(|spec| {
                    spec.id.starts_with(typed)
                        || spec.aliases.iter().any(|alias| alias.starts_with(typed))
                })
                .map(|spec| Suggestion {
                    label: spec.id.to_string(),
                    completion: if exact_argument {
                        format!("/logout {typed} ")
                    } else {
                        format!("/logout {} ", spec.id)
                    },
                    detail: spec.name.to_string(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if let Some(typed_path) = rest.strip_prefix("cd ") {
            return self.directory_suggestions(typed_path);
        }
        if let Some(prefix) = rest.strip_prefix("skills ") {
            if prefix.contains(char::is_whitespace) {
                return Vec::new();
            }
            return self
                .skill_commands
                .iter()
                .filter(|(name, _)| name.starts_with(prefix))
                .map(|(name, description)| Suggestion {
                    label: format!("/skills {name}"),
                    completion: format!("/skills {name} "),
                    detail: description.clone(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                })
                .collect();
        }
        if rest.contains(char::is_whitespace) {
            return Vec::new();
        }
        [
            ("/help", "show commands"),
            ("/model", "switch endpoint or model"),
            (
                "/subagent",
                "run a subagent: /subagent [--bg] [@server[/model]] <prompt>",
            ),
            ("/tasks", "inspect or cancel background subagent tasks"),
            ("/server", "add or remove Ollama server IPs"),
            ("/mcp", "list and enable or disable MCP tools"),
            (
                "/skills",
                "open the skills picker; run with /skills <name> <request>",
            ),
            ("/reload", "rescan instruction files and skills"),
            (
                "/init",
                "create a starter AGENTS.md from the project layout",
            ),
            ("/pin", "include a repository file in project instructions"),
            (
                "/unpin",
                "remove a repository file from pinned instructions",
            ),
            ("/update", "pull latest Hilo source and rebuild the binary"),
            ("/undo", "restore files changed in the previous turn"),
            (
                "/cd",
                "switch project directory; type a path to browse subfolders",
            ),
            ("/login", "log in to a provider"),
            ("/logout", "remove a stored credential"),
            ("/settings", "edit settings"),
            ("/new", "start a new session"),
            (
                "/sessions",
                "restore a saved session, or search with /sessions <text>",
            ),
            ("/resume", "restore a saved session"),
            ("/rename", "set the session title"),
            ("/export", "export the session as JSON"),
            ("/import", "import a session archive"),
            ("/fork", "fork the current session"),
            ("/compact", "summarize active context"),
            ("/diff", "open the latest tool diff"),
            ("/git", "show git status and diff (UI only)"),
            ("/permissions", "inspect policy and manage session grants"),
            ("/status", "show session metrics and live status"),
            ("/copy", "copy latest reply, or /copy code [n]"),
            ("/find", "search transcript text; n/N cycles matches"),
            ("/clear", "clear transcript"),
            ("/reasoning", "toggle reasoning"),
            ("/quit", "exit Hilo"),
        ]
        .into_iter()
        .filter(|(name, _)| name.strip_prefix('/').unwrap_or(name).starts_with(rest))
        .map(|(label, detail)| Suggestion {
            label: label.into(),
            completion: format!("{label} "),
            detail: detail.into(),
            kind: SuggestionKind::Command,
            cursor: None,
        })
        .collect()
    }

    /// Refresh the cached file list used by `@file` mention completion.
    pub fn refresh_project_files(&mut self) {
        self.project_files = hilo_core::project::list_files(Path::new(&self.project));
    }

    /// Current `@mention` token around the cursor: (start, end, prefix after `@`).
    pub(super) fn mention_token(&self) -> Option<(usize, usize, String)> {
        let chars: Vec<char> = self.input.chars().collect();
        let cursor = self.cursor.min(chars.len());
        let mut start = cursor;
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        if chars.get(start) != Some(&'@') {
            return None;
        }
        let mut end = cursor;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        let prefix: String = chars[start + 1..end].iter().collect();
        if prefix.starts_with('@') {
            return None;
        }
        Some((start, end, prefix))
    }

    pub(super) fn mention_suggestions(&self) -> Vec<Suggestion> {
        let Some((start, end, prefix)) = self.mention_token() else {
            return Vec::new();
        };
        let needle = prefix.to_lowercase();
        let mut matches: Vec<(u8, &String)> = self
            .project_files
            .iter()
            .filter_map(|path| {
                if needle.is_empty() {
                    return Some((0, path));
                }
                let lower = path.to_lowercase();
                let file_name = lower.rsplit('/').next().unwrap_or(&lower);
                if lower.starts_with(&needle) {
                    Some((0, path))
                } else if file_name.starts_with(&needle) {
                    Some((1, path))
                } else if lower.contains(&needle) {
                    Some((2, path))
                } else {
                    None
                }
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        matches.truncate(50);

        let chars: Vec<char> = self.input.chars().collect();
        let before: String = chars[..start].iter().collect();
        let after: String = chars[end..].iter().collect();
        let after = after.trim_start();
        matches
            .into_iter()
            .map(|(_, path)| {
                let mention = if path.chars().any(char::is_whitespace) {
                    format!("@\"{path}\"")
                } else {
                    format!("@{path}")
                };
                let completion = format!("{before}{mention} {after}");
                let cursor = before.chars().count() + mention.chars().count() + 1;
                Suggestion {
                    label: path.clone(),
                    completion,
                    detail: "file".into(),
                    kind: SuggestionKind::File,
                    cursor: Some(cursor),
                }
            })
            .collect()
    }

    pub(super) fn directory_suggestions(&self, typed: &str) -> Vec<Suggestion> {
        let typed = typed.trim();
        let typed = typed.strip_prefix('"').unwrap_or(typed);
        let typed = typed.strip_suffix('"').unwrap_or(typed);
        let typed = typed.strip_prefix('\'').unwrap_or(typed);
        let typed = typed.strip_suffix('\'').unwrap_or(typed);
        let (parent, prefix) = if typed == "~" {
            ("~/", "")
        } else {
            match typed.rfind('/') {
                Some(index) => (&typed[..=index], &typed[index + 1..]),
                None => ("", typed),
            }
        };

        let parent_path = if parent == "~" || parent.starts_with("~/") {
            let Some(home) = dirs::home_dir() else {
                return Vec::new();
            };
            if parent == "~" {
                home
            } else {
                home.join(parent.trim_start_matches("~/"))
            }
        } else if Path::new(parent).is_absolute() {
            PathBuf::from(parent)
        } else {
            Path::new(&self.project).join(parent)
        };

        let Ok(entries) = fs::read_dir(parent_path) else {
            return Vec::new();
        };
        let mut names = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if !name.starts_with(prefix)
                    || (name.starts_with('.') && !prefix.starts_with('.'))
                    || !entry.path().is_dir()
                {
                    return None;
                }
                Some(name)
            })
            .collect::<Vec<_>>();
        names.sort_unstable();

        names
            .into_iter()
            .map(|name| {
                let path = format!("{parent}{name}/");
                let argument = if path.chars().any(char::is_whitespace) {
                    format!("\"{path}\"")
                } else {
                    path.clone()
                };
                Suggestion {
                    label: format!("{name}/"),
                    completion: format!("/cd {argument}"),
                    detail: "directory".into(),
                    kind: SuggestionKind::Command,
                    cursor: None,
                }
            })
            .collect()
    }
}
