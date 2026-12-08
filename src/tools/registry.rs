use std::{collections::BTreeMap, sync::Arc};

use serde_json::Value;

use crate::provider::ToolDefinition;

use super::types::{Risk, Tool, ToolContext, ToolOutcome};

/// Holds the tools currently enabled for a session.
#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<&'static str, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name(), tool);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.tools.keys().copied().collect()
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools.values().map(|tool| tool.definition()).collect()
    }

    pub fn risk(&self, name: &str, args: &Value) -> Option<Risk> {
        self.tools.get(name).map(|tool| tool.risk(args))
    }

    /// Execute a tool, converting an unknown name into a recoverable result.
    pub async fn execute(&self, ctx: &ToolContext, name: &str, args: Value) -> ToolOutcome {
        match self.tools.get(name) {
            Some(tool) => tool.execute(ctx, args).await,
            None => ToolOutcome::error(format!(
                "unknown tool '{name}'; available tools: {}",
                self.names().join(", ")
            )),
        }
    }
}
