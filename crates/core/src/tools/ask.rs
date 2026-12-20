use async_trait::async_trait;
use serde_json::{Value, json};

use crate::interaction::{QuestionOption, QuestionRequest, UserQuestion};

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

const MAX_QUESTIONS: usize = 5;
const MAX_OPTIONS: usize = 6;
const MAX_QUESTION_CHARS: usize = 500;
const MAX_HEADER_CHARS: usize = 24;
const MAX_LABEL_CHARS: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 160;

/// Ask the user structured choice questions, with optional custom/follow-up
/// answers. Execution itself is handled by the agent through `AgentUi`; the
/// tool only owns its schema and argument validation.
pub struct AskUserTool;

/// The model-facing description of the question protocol.
const DESCRIPTION: &str = "Ask the user one or more structured questions with choices. Use this when a decision or missing preference genuinely needs the user's input instead of guessing. Each question has 2-6 options and may allow a custom answer/follow-up. Prefer a small batch of focused questions over many separate calls. The result is JSON containing the selected option labels and any custom answer for every question. If the user dismisses the prompt, the tool returns an error result.";

#[async_trait]
impl Tool for AskUserTool {
    fn name(&self) -> &'static str {
        "ask_user"
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "Questions to ask the user, in order",
                    "minItems": 1,
                    "maxItems": MAX_QUESTIONS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "header": {
                                "type": "string",
                                "description": "Short label for the question (recommended max 12 characters)"
                            },
                            "question": {
                                "type": "string",
                                "description": "Full question text"
                            },
                            "options": {
                                "type": "array",
                                "minItems": 2,
                                "maxItems": MAX_OPTIONS,
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "label": {
                                            "type": "string",
                                            "description": "Short option label"
                                        },
                                        "description": {
                                            "type": "string",
                                            "description": "Optional explanation shown with the option"
                                        }
                                    },
                                    "required": ["label"]
                                }
                            },
                            "multi_select": {
                                "type": "boolean",
                                "description": "Allow selecting more than one option (default false)"
                            },
                            "allow_custom": {
                                "type": "boolean",
                                "description": "Allow a custom/free-text answer or follow-up (default true)"
                            }
                        },
                        "required": ["question", "options"]
                    }
                }
            },
            "required": ["questions"]
        })
    }

    fn risk(&self, _args: &Value) -> Risk {
        Risk::ReadOnly
    }

    fn question(&self, args: &Value) -> Option<Result<QuestionRequest, String>> {
        Some(parse_question_request(args))
    }

    async fn execute(&self, _ctx: &ToolContext, _args: Value) -> ToolOutcome {
        ToolOutcome::error("ask_user requires an interactive client; the questions were not shown")
    }
}

fn parse_question_request(args: &Value) -> Result<QuestionRequest, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "ask_user arguments must be a JSON object".to_string())?;
    let raw_questions = object
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| "ask_user requires a 'questions' array".to_string())?;
    if raw_questions.is_empty() {
        return Err("ask_user requires at least one question".to_string());
    }
    if raw_questions.len() > MAX_QUESTIONS {
        return Err(format!(
            "ask_user accepts at most {MAX_QUESTIONS} questions per call"
        ));
    }

    let mut questions = Vec::with_capacity(raw_questions.len());
    for (index, raw) in raw_questions.iter().enumerate() {
        let path = format!("questions[{index}]");
        let object = raw
            .as_object()
            .ok_or_else(|| format!("{path} must be an object"))?;

        let question = required_string(object, "question", &path, MAX_QUESTION_CHARS)?;
        let header = match object.get("header") {
            None | Some(Value::Null) => format!("Question {}", index + 1),
            Some(value) => {
                let header = value
                    .as_str()
                    .ok_or_else(|| format!("{path}.header must be a string"))?
                    .trim();
                if header.is_empty() {
                    format!("Question {}", index + 1)
                } else if header.chars().count() > MAX_HEADER_CHARS {
                    return Err(format!(
                        "{path}.header must be at most {MAX_HEADER_CHARS} characters"
                    ));
                } else {
                    header.to_string()
                }
            }
        };

        let raw_options = object
            .get("options")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{path} requires an 'options' array"))?;
        if raw_options.len() < 2 {
            return Err(format!("{path}.options must contain at least 2 options"));
        }
        if raw_options.len() > MAX_OPTIONS {
            return Err(format!(
                "{path}.options accepts at most {MAX_OPTIONS} options"
            ));
        }
        let mut options = Vec::with_capacity(raw_options.len());
        for (option_index, raw_option) in raw_options.iter().enumerate() {
            let option_path = format!("{path}.options[{option_index}]");
            let option_object = raw_option
                .as_object()
                .ok_or_else(|| format!("{option_path} must be an object"))?;
            let label = required_string(option_object, "label", &option_path, MAX_LABEL_CHARS)?;
            if options
                .iter()
                .any(|option: &QuestionOption| option.label.eq_ignore_ascii_case(&label))
            {
                return Err(format!(
                    "{option_path}.label duplicates another option '{label}'"
                ));
            }
            let description = match option_object.get("description") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let description = value
                        .as_str()
                        .ok_or_else(|| format!("{option_path}.description must be a string"))?
                        .trim();
                    if description.is_empty() {
                        None
                    } else if description.chars().count() > MAX_DESCRIPTION_CHARS {
                        return Err(format!(
                            "{option_path}.description must be at most {MAX_DESCRIPTION_CHARS} characters"
                        ));
                    } else {
                        Some(description.to_string())
                    }
                }
            };
            options.push(QuestionOption { label, description });
        }

        let multi_select = optional_bool(object, "multi_select", &path)?.unwrap_or(false);
        let allow_custom = optional_bool(object, "allow_custom", &path)?.unwrap_or(true);
        questions.push(UserQuestion {
            header,
            question,
            options,
            multi_select,
            allow_custom,
        });
    }
    Ok(QuestionRequest::new(questions))
}

fn required_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
    path: &str,
    max_chars: usize,
) -> Result<String, String> {
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{path}.{key} must be a string"))?
        .trim();
    if value.is_empty() {
        return Err(format!("{path}.{key} must not be empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!(
            "{path}.{key} must be at most {max_chars} characters"
        ));
    }
    Ok(value.to_string())
}

fn optional_bool(
    object: &serde_json::Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<Option<bool>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("{path}.{key} must be a boolean")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_args() -> Value {
        json!({
            "questions": [
                {
                    "header": "Database",
                    "question": "Which database should I use?",
                    "options": [
                        { "label": "SQLite", "description": "Local and simple" },
                        { "label": "PostgreSQL" }
                    ]
                }
            ]
        })
    }

    #[test]
    fn parses_valid_questions_with_defaults() {
        let request = parse_question_request(&valid_args()).unwrap();
        assert_eq!(request.questions.len(), 1);
        let question = &request.questions[0];
        assert_eq!(question.header, "Database");
        assert_eq!(question.options.len(), 2);
        assert!(!question.multi_select);
        assert!(question.allow_custom);
        assert!(request.id.starts_with("question_"));
    }

    #[test]
    fn rejects_missing_questions_and_bad_options() {
        assert!(parse_question_request(&json!({})).is_err());
        assert!(
            parse_question_request(&json!({
                "questions": [{
                    "question": "Pick",
                    "options": [{ "label": "Only" }]
                }]
            }))
            .is_err()
        );
        assert!(
            parse_question_request(&json!({
                "questions": [{
                    "question": "Pick",
                    "options": [
                        { "label": "Same" },
                        { "label": "same" }
                    ]
                }]
            }))
            .is_err()
        );
    }

    #[test]
    fn rejects_too_many_questions_and_bad_flags() {
        let questions: Vec<Value> = (0..=MAX_QUESTIONS)
            .map(|index| {
                json!({
                    "question": format!("Q{index}"),
                    "options": [{ "label": "A" }, { "label": "B" }]
                })
            })
            .collect();
        assert!(parse_question_request(&json!({ "questions": questions })).is_err());

        let mut args = valid_args();
        args["questions"][0]["multi_select"] = json!("yes");
        assert!(parse_question_request(&args).is_err());
    }
}
