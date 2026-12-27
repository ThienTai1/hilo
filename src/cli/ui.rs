//! CLI presentation: help text, usage reporting, tool output, and question prompts.

use async_trait::async_trait;

use super::auth::provider_ids;
use super::*;

pub(super) fn print_help() {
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

pub(super) fn report_usage(outcome: &crate::agent::TurnOutcome) {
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
pub(super) struct CliUi;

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

pub(super) fn ask_user_cli(request: &QuestionRequest) -> Option<QuestionResponse> {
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

pub(super) fn read_cli_line() -> Option<String> {
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim_end_matches(['\r', '\n']).trim().to_string()),
    }
}

pub(super) fn parse_single_selection(line: &str, question: &UserQuestion) -> Option<String> {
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

pub(super) fn parse_multi_selection(line: &str, option_count: usize) -> Option<Vec<usize>> {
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

pub(super) fn compact(text: &str) -> String {
    if text.chars().count() > 120 {
        let short: String = text.chars().take(120).collect();
        format!("{short}…")
    } else {
        text.to_string()
    }
}

pub(super) fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    compact(line)
}
