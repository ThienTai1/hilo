use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::resources::Skill;

use super::types::{Tool, ToolContext, ToolOutcome};

/// Load full instructions for a skill from the already-discovered allowlist.
pub struct LoadSkillTool {
    skills: Arc<Vec<Skill>>,
}

impl LoadSkillTool {
    pub fn new(skills: Vec<Skill>) -> Self {
        Self {
            skills: Arc::new(skills),
        }
    }
}

#[async_trait]
impl Tool for LoadSkillTool {
    fn name(&self) -> &str {
        "load_skill"
    }

    fn description(&self) -> &str {
        "Load the full instructions for a discovered skill when its description matches the user's task."
    }

    fn parameters(&self) -> Value {
        let names: Vec<&str> = self
            .skills
            .iter()
            .filter(|skill| !skill.disable_model_invocation)
            .map(|skill| skill.name.as_str())
            .collect();
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "enum": names,
                    "description": "Name of a discovered skill"
                }
            },
            "required": ["name"]
        })
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> ToolOutcome {
        let Some(name) = args.get("name").and_then(Value::as_str) else {
            return ToolOutcome::error("load_skill: missing required 'name' argument");
        };
        let Some(skill) = self
            .skills
            .iter()
            .find(|skill| skill.name == name && !skill.disable_model_invocation)
        else {
            return ToolOutcome::error(format!(
                "load_skill: unknown or unavailable skill '{name}'"
            ));
        };
        let content = match std::fs::read_to_string(&skill.path) {
            Ok(content) => content,
            Err(error) => {
                return ToolOutcome::error(format!(
                    "load_skill: cannot read '{}' ({error})",
                    skill.path.display()
                ));
            }
        };
        let Some((_, frontmatter_and_body)) = content.split_once("---") else {
            return ToolOutcome::error(format!("load_skill: '{}' has invalid frontmatter", name));
        };
        let Some((_, body)) = frontmatter_and_body.split_once("---") else {
            return ToolOutcome::error(format!("load_skill: '{}' has invalid frontmatter", name));
        };
        let body = body.trim();
        if body.is_empty() {
            return ToolOutcome::error(format!("load_skill: '{}' has no instructions", name));
        }
        ToolOutcome::ok(ctx.truncate(&format!(
            "Skill: {}\nDescription: {}\nPath: {}\n\n{}",
            skill.name,
            skill.description,
            skill.path.display(),
            body
        )))
    }
}
