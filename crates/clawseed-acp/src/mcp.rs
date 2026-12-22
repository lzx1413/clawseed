//! Minimal stdio MCP client used for ACP `mcpServers`.
//!
//! Server processes are only started when `[acp].allow_client_mcp = true`;
//! child processes are killed on drop. Protocol handling lives in
//! `clawseed_agent::mcp`, shared with the core runtime.

use clawseed_agent::mcp::{self as shared_mcp, McpClient};
use clawseed_api::tool::Tool;
use clawseed_config::schema::{McpServerConfig, McpTransport};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

const DEFAULT_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub(crate) fn parse_server_specs(servers: &Value) -> Result<Vec<McpServerSpec>, String> {
    let list = servers
        .as_array()
        .ok_or_else(|| "mcpServers must be an array".to_string())?;
    let mut out = Vec::with_capacity(list.len());
    for (index, server) in list.iter().enumerate() {
        let Some(object) = server.as_object() else {
            return Err(format!("mcpServers[{index}] must be an object"));
        };
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("mcpServers[{index}] missing name"))?
            .to_string();
        let command = object
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .ok_or_else(|| format!("mcpServers[{index}] missing command"))?
            .to_string();
        let args = object
            .get("args")
            .and_then(Value::as_array)
            .map(|args| {
                args.iter()
                    .map(|arg| {
                        arg.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("mcpServers[{index}] args must be strings"))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default();
        let env = parse_env(object.get("env"), index)?;
        out.push(McpServerSpec {
            name,
            command,
            args,
            env,
        });
    }
    Ok(out)
}

fn parse_env(value: Option<&Value>, index: usize) -> Result<Vec<(String, String)>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    if let Some(list) = value.as_array() {
        let mut env = Vec::with_capacity(list.len());
        for item in list {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("mcpServers[{index}] env entry missing name"))?;
            let value = item
                .get("value")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("mcpServers[{index}] env entry missing value"))?;
            env.push((name.to_string(), value.to_string()));
        }
        return Ok(env);
    }
    if let Some(map) = value.as_object() {
        return map
            .iter()
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|value| (name.clone(), value.to_string()))
                    .ok_or_else(|| format!("mcpServers[{index}] env values must be strings"))
            })
            .collect();
    }
    Err(format!(
        "mcpServers[{index}] env must be an array or object"
    ))
}

pub(crate) async fn connect_stdio(
    spec: &McpServerSpec,
    cwd: &Path,
) -> anyhow::Result<(Arc<McpClient>, Vec<Box<dyn Tool>>)> {
    let config = McpServerConfig {
        name: spec.name.clone(),
        enabled: true,
        transport: McpTransport::Stdio,
        command: Some(spec.command.clone()),
        args: spec.args.clone(),
        env: spec.env.iter().cloned().collect(),
        cwd: None,
        url: None,
        headers: Default::default(),
        tool_call_timeout_ms: DEFAULT_TIMEOUT_MS,
        fail_on_startup_error: true,
        reconnect: Default::default(),
    };
    let (client, defs) = shared_mcp::client::connect_stdio(&config, Some(cwd)).await?;
    let tools = shared_mcp::tools_for_client(&spec.name, Arc::clone(&client), defs);
    Ok((client, tools))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_mcp_server_env_arrays_and_objects() {
        let specs = parse_server_specs(&json!([
            {
                "name": "peer",
                "command": "node",
                "args": ["peer.js"],
                "env": [{"name": "A", "value": "1"}]
            },
            {
                "name": "peer2",
                "command": "node",
                "args": [],
                "env": {"B": "2"}
            }
        ]))
        .unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].env, vec![("A".into(), "1".into())]);
        assert_eq!(specs[1].env, vec![("B".into(), "2".into())]);
        assert!(parse_server_specs(&json!([{"name": "bad"}])).is_err());
    }
}
