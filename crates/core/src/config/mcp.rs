//! Configured Model Context Protocol servers.

use serde::{Deserialize, Serialize};

/// Configured MCP servers. Servers stay connected only when the user opens
/// the MCP picker; their tools remain disabled until explicitly enabled.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpConfig {
    #[serde(default)]
    pub servers: Vec<hilo_mcp::ServerConfig>,
}
