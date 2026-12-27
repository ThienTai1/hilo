//! MCP catalog, tool toggles, and Codex MCP import.

use std::fs;

use crate::error::{HiloError, Result};

use super::App;

impl App {
    /// Connect configured MCP servers and return their tool catalog.
    pub async fn mcp_catalog(&self) -> Result<Vec<crate::mcp::McpToolSummary>> {
        self.mcp.catalog().await
    }

    /// Enable or disable an MCP tool for this application session.
    pub async fn set_mcp_tool_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        self.mcp.toggle(name, enabled).await
    }

    /// Import MCP servers from the user's Codex configuration.
    pub fn import_codex_mcp(&self) -> Result<usize> {
        let path = dirs::home_dir()
            .ok_or_else(|| HiloError::Config("cannot find home directory".into()))?
            .join(".codex")
            .join("config.toml");
        let raw = fs::read_to_string(&path).map_err(|error| {
            HiloError::Config(format!(
                "cannot read Codex config {}: {error}",
                path.display()
            ))
        })?;
        let imported = crate::mcp::import_codex_config(&raw)?;
        let mut config = self
            .config
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let mut updated = config.clone();
        let mut added = 0;
        for server in &imported {
            if !updated
                .mcp
                .servers
                .iter()
                .any(|existing| existing.name == server.name)
            {
                updated.mcp.servers.push(server.clone());
                added += 1;
            }
        }
        updated.save(&self.config_path)?;
        self.mcp.add_servers(&imported)?;
        *config = updated;
        Ok(added)
    }

    pub fn clear_mcp_tools(&self) {
        self.mcp.clear_enabled();
    }
}
