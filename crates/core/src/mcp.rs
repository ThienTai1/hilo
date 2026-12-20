//! MCP server connection and per-session tool activation.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
};

use hilo_mcp::{Connection, McpError, ServerConfig, ToolDescription, namespaced_tool_name};

use crate::{
    error::{HiloError, Result},
    tools::{Risk, Tool, ToolContext, ToolOutcome, ToolRegistry},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolSummary {
    pub server: String,
    pub name: String,
    pub qualified_name: String,
    pub description: String,
    pub enabled: bool,
}

#[derive(Default)]
pub struct McpHub {
    configs: RwLock<Vec<ServerConfig>>,
    connections: tokio::sync::RwLock<HashMap<String, Arc<Connection>>>,
    enabled: RwLock<HashSet<String>>,
}

impl McpHub {
    pub fn new(configs: Vec<ServerConfig>) -> Self {
        Self {
            configs: RwLock::new(configs),
            ..Self::default()
        }
    }

    pub fn configured_servers(&self) -> Vec<String> {
        self.configs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|server| server.name.clone())
            .collect()
    }

    pub fn add_servers(&self, servers: &[ServerConfig]) -> Result<usize> {
        let mut configs = self
            .configs
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let mut added = 0;
        for server in servers {
            if !configs.iter().any(|existing| existing.name == server.name) {
                configs.push(server.clone());
                added += 1;
            }
        }
        Ok(added)
    }

    pub fn clear_enabled(&self) {
        self.enabled
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    async fn connect(&self, config: &ServerConfig) -> Result<Arc<Connection>> {
        if let Some(connection) = self.connections.read().await.get(&config.name).cloned() {
            return Ok(connection);
        }
        let connection = Arc::new(Connection::connect(config).await.map_err(map_error)?);
        let mut connections = self.connections.write().await;
        Ok(connections
            .entry(config.name.clone())
            .or_insert_with(|| connection.clone())
            .clone())
    }

    pub async fn catalog(&self) -> Result<Vec<McpToolSummary>> {
        let configs = self
            .configs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let enabled = self
            .enabled
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut catalog = Vec::new();
        for config in &configs {
            let connection = self.connect(config).await?;
            for tool in connection.tools().await.map_err(map_error)? {
                let qualified_name = namespaced_tool_name(&tool.server, &tool.name);
                catalog.push(McpToolSummary {
                    server: tool.server,
                    name: tool.name,
                    enabled: enabled.contains(&qualified_name),
                    qualified_name,
                    description: tool.description,
                });
            }
        }
        Ok(catalog)
    }

    pub async fn toggle(&self, qualified_name: &str, enabled: bool) -> Result<()> {
        let exists = self
            .catalog()
            .await?
            .iter()
            .any(|tool| tool.qualified_name == qualified_name);
        if !exists {
            return Err(HiloError::Config(format!(
                "unknown MCP tool '{qualified_name}'"
            )));
        }
        let mut active = self
            .enabled
            .write()
            .unwrap_or_else(|error| error.into_inner());
        if enabled {
            active.insert(qualified_name.to_owned());
        } else {
            active.remove(qualified_name);
        }
        Ok(())
    }

    pub async fn active_registry(&self) -> Result<ToolRegistry> {
        let configs = self
            .configs
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let enabled = self
            .enabled
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut registry = ToolRegistry::new();
        if enabled.is_empty() {
            return Ok(registry);
        }
        for config in &configs {
            let prefix = format!("mcp__{}__", server_namespace(&config.name));
            if !enabled.iter().any(|name| name.starts_with(&prefix)) {
                continue;
            }
            let connection = self.connect(config).await?;
            for description in connection.tools().await.map_err(map_error)? {
                let name = namespaced_tool_name(&description.server, &description.name);
                if enabled.contains(&name) {
                    registry.register(Arc::new(McpTool {
                        name,
                        description,
                        connection: connection.clone(),
                    }));
                }
            }
        }
        Ok(registry)
    }
}

fn server_namespace(name: &str) -> String {
    name.bytes()
        .map(|byte| {
            if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
                (byte as char).to_string()
            } else {
                format!("_{byte:02x}")
            }
        })
        .collect()
}

/// Import compatible MCP entries from Codex's config.toml without importing
/// literal environment values that could contain credentials.
pub fn import_codex_config(raw: &str) -> Result<Vec<ServerConfig>> {
    let document: toml::Value = toml::from_str(raw)?;
    let Some(entries) = document.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Err(HiloError::Config(
            "Codex config has no [mcp_servers] entries".into(),
        ));
    };
    let mut imported = Vec::new();
    for (name, value) in entries {
        let table = value.as_table().ok_or_else(|| {
            HiloError::Config(format!("Codex MCP entry '{name}' must be a table"))
        })?;
        if let Some(url) = table.get("url").and_then(toml::Value::as_str) {
            let mut header_env = std::collections::BTreeMap::new();
            if let Some(env_name) = table
                .get("bearer_token_env_var")
                .and_then(toml::Value::as_str)
            {
                header_env.insert("Authorization".into(), env_name.to_owned());
            }
            if let Some(headers) = table
                .get("env_http_headers")
                .and_then(toml::Value::as_table)
            {
                for (header, env_name) in headers {
                    if let Some(env_name) = env_name.as_str() {
                        header_env.insert(header.clone(), env_name.to_owned());
                    }
                }
            }
            imported.push(ServerConfig {
                name: name.clone(),
                transport: hilo_mcp::TransportConfig::StreamableHttp {
                    url: url.into(),
                    header_env,
                },
            });
            continue;
        }
        let command = table
            .get("command")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| {
                HiloError::Config(format!("Codex MCP entry '{name}' has no command or url"))
            })?;
        let args = table
            .get("args")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
        let mut env_vars = std::collections::BTreeMap::new();
        if let Some(variables) = table.get("env").and_then(toml::Value::as_table) {
            for (key, value) in variables {
                let value = value.as_str().unwrap_or_default();
                if !value.starts_with("${") || !value.ends_with('}') {
                    return Err(HiloError::Config(format!(
                        "Codex MCP entry '{name}' contains a literal env value for '{key}'; replace it with an environment reference before importing"
                    )));
                }
                env_vars.insert(key.clone(), value.to_owned());
            }
        }
        imported.push(ServerConfig {
            name: name.clone(),
            transport: hilo_mcp::TransportConfig::Stdio {
                command: command.into(),
                args,
                env: env_vars,
            },
        });
    }
    hilo_mcp::validate_servers(&imported).map_err(|error| HiloError::Config(error.to_string()))?;
    Ok(imported)
}

struct McpTool {
    name: String,
    description: ToolDescription,
    connection: Arc<Connection>,
}

#[async_trait::async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn description(&self) -> &str {
        &self.description.description
    }
    fn parameters(&self) -> serde_json::Value {
        self.description.input_schema.clone()
    }
    fn risk(&self, _args: &serde_json::Value) -> Risk {
        Risk::External
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> ToolOutcome {
        match tokio::time::timeout(
            ctx.timeout,
            self.connection.call(&self.description.name, args),
        )
        .await
        {
            Ok(Ok(value)) => ToolOutcome::ok(ctx.truncate(&value.to_string())),
            Ok(Err(error)) => ToolOutcome::error(error.to_string()),
            Err(_) => ToolOutcome::error(format!(
                "MCP tool '{}' timed out after {} seconds",
                self.name,
                ctx.timeout.as_secs()
            )),
        }
    }
}

fn map_error(error: McpError) -> HiloError {
    HiloError::Config(error.to_string())
}
