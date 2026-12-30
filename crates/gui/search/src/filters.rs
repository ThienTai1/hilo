//! Case-insensitive filters for sessions, models, MCP tools, and skills.

use hilo_core::app::EndpointSummary;
use hilo_core::mcp::McpToolSummary;
use hilo_core::session::SessionMeta;

pub fn filter_sessions(sessions: &[SessionMeta], query: &str) -> Vec<SessionMeta> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return sessions.to_vec();
    }
    sessions
        .iter()
        .filter(|meta| {
            meta.display_name().to_lowercase().contains(&needle)
                || meta.id.to_lowercase().contains(&needle)
                || meta.endpoint.to_lowercase().contains(&needle)
                || meta.model.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

pub fn filter_models(models: &[String], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    models
        .iter()
        .filter(|model| needle.is_empty() || model.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

pub fn filter_endpoints(endpoints: &[EndpointSummary], query: &str) -> Vec<EndpointSummary> {
    let needle = query.trim().to_lowercase();
    endpoints
        .iter()
        .filter(|endpoint| {
            needle.is_empty()
                || endpoint.name.to_lowercase().contains(&needle)
                || endpoint.provider.to_lowercase().contains(&needle)
                || endpoint.model.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

pub fn filter_mcp(items: &[McpToolSummary], query: &str) -> Vec<McpToolSummary> {
    let needle = query.trim().to_lowercase();
    items
        .iter()
        .filter(|tool| {
            needle.is_empty()
                || tool.qualified_name.to_lowercase().contains(&needle)
                || tool.server.to_lowercase().contains(&needle)
                || tool.description.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

pub fn filter_skills(skills: &[(String, String)], query: &str) -> Vec<(String, String)> {
    let needle = query.trim().to_lowercase();
    skills
        .iter()
        .filter(|(name, description)| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || description.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_models_and_skills() {
        let models = vec!["gpt-4o".to_string(), "claude-3".to_string()];
        assert_eq!(filter_models(&models, "GPT"), vec!["gpt-4o".to_string()]);
        let skills = vec![
            ("review".to_string(), "code review".to_string()),
            ("docs".to_string(), "write docs".to_string()),
        ];
        assert_eq!(filter_skills(&skills, "docs").len(), 1);
        assert_eq!(filter_models(&models, "  ").len(), 2);
    }
}
