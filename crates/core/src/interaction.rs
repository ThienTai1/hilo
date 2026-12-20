//! Structured user interaction requested by a tool.
//!
//! A question request is model-authored input to a presentation boundary: the
//! agent validates and carries it, while clients render choices and return a
//! structured response. Nothing here touches the terminal or session storage.

use serde::{Deserialize, Serialize};

/// One selectable option in an interactive question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One question shown to the user: choices plus an optional custom answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestion {
    /// Short display label, e.g. "Database".
    pub header: String,
    /// The full question text.
    pub question: String,
    pub options: Vec<QuestionOption>,
    /// Allow selecting more than one option.
    #[serde(default)]
    pub multi_select: bool,
    /// Allow a free-text/custom answer or follow-up in addition to choices.
    #[serde(default = "default_true")]
    pub allow_custom: bool,
}

fn default_true() -> bool {
    true
}

/// A validated batch of questions awaiting a client response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionRequest {
    pub id: String,
    pub questions: Vec<UserQuestion>,
}

impl QuestionRequest {
    pub fn new(questions: Vec<UserQuestion>) -> Self {
        Self {
            id: format!("question_{}", uuid::Uuid::new_v4().simple()),
            questions,
        }
    }
}

/// The user's answer to one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    pub header: String,
    pub question: String,
    /// Selected option labels. Empty when only a custom answer was given.
    pub selected: Vec<String>,
    /// Optional free-text/custom answer or follow-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

/// The complete response returned to the model as a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionResponse {
    pub answers: Vec<QuestionAnswer>,
}
