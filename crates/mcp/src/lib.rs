//! Standalone MCP client protocol and transport layer.
//!
//! This crate deliberately does not depend on hilo-core; the core adapts
//! discovered MCP tools to its tool and permission interfaces.

use std::{
    collections::{BTreeMap, HashMap},
    env,
};

use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, Tool as ProtocolTool},
    service::{RoleClient, RunningService},
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TransportConfig {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    StreamableHttp {
        url: String,
        /// Header names mapped to environment-variable names.
        #[serde(default)]
        header_env: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerConfig {
    pub name: String,
    pub transport: TransportConfig,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDescription {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Error)]
pub enum McpError {
    #[error("invalid MCP server config: {0}")]
    Config(String),
    #[error("MCP server '{server}' failed: {message}")]
    Server { server: String, message: String },
}

/// A connected MCP server. The SDK handles initialization, pagination,
/// JSON-RPC, and Streamable HTTP event streams.
pub struct Connection {
    name: String,
    service: RunningService<RoleClient, ()>,
}

impl Connection {
    pub async fn connect(config: &ServerConfig) -> Result<Self, McpError> {
        if config.name.trim().is_empty() {
            return Err(McpError::Config("server name cannot be empty".into()));
        }
        let service = match &config.transport {
            TransportConfig::Stdio {
                command,
                args,
                env: vars,
            } => {
                let mut cmd = Command::new(command);
                cmd.args(args).envs(resolve_env(vars)?);
                ().serve(
                    TokioChildProcess::new(cmd).map_err(|error| McpError::Server {
                        server: config.name.clone(),
                        message: error.to_string(),
                    })?,
                )
                .await
            }
            TransportConfig::StreamableHttp { url, header_env } => {
                if url.trim().is_empty() {
                    return Err(McpError::Config(format!(
                        "server '{}' has an empty URL",
                        config.name
                    )));
                }
                let mut headers = HashMap::new();
                let mut auth = None;
                for (name, env_name) in header_env {
                    let value = env::var(env_name).map_err(|_| {
                        McpError::Config(format!("environment variable '{env_name}' is not set"))
                    })?;
                    if name.eq_ignore_ascii_case("authorization") {
                        auth = Some(value.strip_prefix("Bearer ").unwrap_or(&value).to_owned());
                    } else {
                        let header_name = http::header::HeaderName::from_bytes(name.as_bytes())
                            .map_err(|error| {
                                McpError::Config(format!("invalid HTTP header name: {error}"))
                            })?;
                        let header_value =
                            http::header::HeaderValue::from_str(&value).map_err(|error| {
                                McpError::Config(format!(
                                    "invalid value for HTTP header '{name}': {error}"
                                ))
                            })?;
                        headers.insert(header_name, header_value);
                    }
                }
                let mut transport_config =
                    StreamableHttpClientTransportConfig::with_uri(url.clone())
                        .custom_headers(headers);
                if let Some(token) = auth {
                    transport_config = transport_config.auth_header(token);
                }
                ().serve(StreamableHttpClientTransport::with_client(
                    rmcp_reqwest::Client::new(),
                    transport_config,
                ))
                .await
            }
        }
        .map_err(|error| McpError::Server {
            server: config.name.clone(),
            message: error.to_string(),
        })?;
        Ok(Self {
            name: config.name.clone(),
            service,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub async fn tools(&self) -> Result<Vec<ToolDescription>, McpError> {
        self.service
            .list_all_tools()
            .await
            .map(|tools| {
                tools
                    .into_iter()
                    .map(|tool| map_tool(&self.name, tool))
                    .collect()
            })
            .map_err(|error| self.server_error(error))
    }

    pub async fn call(&self, name: &str, arguments: Value) -> Result<Value, McpError> {
        let arguments = arguments.as_object().cloned().unwrap_or_default();
        self.service
            .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(arguments))
            .await
            .map(|result| serde_json::to_value(result).unwrap_or(Value::Null))
            .map_err(|error| self.server_error(error))
    }

    fn server_error(&self, error: impl std::fmt::Display) -> McpError {
        McpError::Server {
            server: self.name.clone(),
            message: error.to_string(),
        }
    }
}

fn map_tool(server: &str, tool: ProtocolTool) -> ToolDescription {
    ToolDescription {
        server: server.to_owned(),
        name: tool.name.to_string(),
        description: tool
            .description
            .map(|description| description.to_string())
            .unwrap_or_default(),
        input_schema: Value::Object((*tool.input_schema).clone()),
    }
}

fn resolve_env(values: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, McpError> {
    values
        .iter()
        .map(|(key, value)| {
            let value = value
                .strip_prefix("${")
                .and_then(|value| value.strip_suffix('}'))
                .map(|name| {
                    env::var(name).map_err(|_| {
                        McpError::Config(format!("environment variable '{name}' is not set"))
                    })
                })
                .unwrap_or_else(|| Ok(value.clone()))?;
            Ok((key.clone(), value))
        })
        .collect()
}

pub fn validate_servers(servers: &[ServerConfig]) -> Result<(), McpError> {
    let mut names = std::collections::HashSet::new();
    for server in servers {
        if server.name.trim().is_empty() || !names.insert(server.name.as_str()) {
            return Err(McpError::Config(format!(
                "invalid or duplicate server name '{}'",
                server.name
            )));
        }
        if let TransportConfig::Stdio { command, .. } = &server.transport
            && command.trim().is_empty()
        {
            return Err(McpError::Config(format!(
                "server '{}' has an empty command",
                server.name
            )));
        }
    }
    Ok(())
}

pub fn namespaced_tool_name(server: &str, tool: &str) -> String {
    format!("mcp__{}__{}", sanitize(server), sanitize(tool))
}

fn sanitize(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_lowercase() || byte.is_ascii_digit() {
                (byte as char).to_string()
            } else {
                format!("_{byte:02x}")
            }
        })
        .collect()
}

pub fn object_schema(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}
