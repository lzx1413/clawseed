//! Shared gateway MCP registry state and hot reload helpers.

use crate::AppState;
use clawseed_agent::mcp::McpRegistry;
use clawseed_api::tool::Tool;
use clawseed_api::tool_registry::{ToolRegistry, ToolSource};
use clawseed_config::schema::McpConfig;
use std::collections::HashMap;
use std::sync::Arc;

/// Current MCP tool generation. Connections read this when they are created;
/// existing sessions keep their previous tool generation so their provider
/// prompt prefix stays byte-stable.
pub type SharedMcpRegistry = Arc<parking_lot::RwLock<Arc<McpRegistry>>>;

pub fn empty_shared_mcp_registry() -> SharedMcpRegistry {
    Arc::new(parking_lot::RwLock::new(Arc::new(McpRegistry::empty())))
}

/// Connect all configured MCP servers. Returns an empty registry when MCP is
/// disabled or no servers are configured.
pub async fn connect_from_config(
    config: &McpConfig,
    workspace: &std::path::Path,
) -> anyhow::Result<Arc<McpRegistry>> {
    if config.servers.is_empty() {
        return Ok(Arc::new(McpRegistry::empty()));
    }
    if !config.enabled {
        return Ok(Arc::new(McpRegistry::disabled(&config.servers)));
    }
    McpRegistry::connect_all_with_workspace(&config.servers, Some(workspace))
        .await
        .map(Arc::new)
}

fn is_mcp_source(source: Option<&ToolSource>) -> bool {
    matches!(source, Some(ToolSource::Mcp { .. }))
}

/// Replace all MCP-sourced tools in a shared bundle while preserving built-in,
/// plugin, and other tools.
pub fn replace_shared_mcp_tools(
    current_tools: &[Arc<dyn Tool>],
    current_sources: &HashMap<String, ToolSource>,
    new_tools: &[(Arc<dyn Tool>, ToolSource)],
) -> (Vec<Arc<dyn Tool>>, HashMap<String, ToolSource>) {
    let mut tools: Vec<Arc<dyn Tool>> = current_tools
        .iter()
        .filter(|tool| !is_mcp_source(current_sources.get(tool.name())))
        .cloned()
        .collect();
    let mut sources: HashMap<String, ToolSource> = current_sources
        .iter()
        .filter(|(_, source)| !matches!(source, ToolSource::Mcp { .. }))
        .map(|(name, source)| (name.clone(), source.clone()))
        .collect();
    for (tool, source) in new_tools {
        sources.insert(tool.name().to_string(), source.clone());
        tools.push(Arc::clone(tool));
    }
    (tools, sources)
}

/// Swap the global `/api/tools` registry's MCP entries to match `new_tools`.
pub fn sync_global_tool_registry(state: &AppState, new_tools: &[(Arc<dyn Tool>, ToolSource)]) {
    let Some(registry) = state
        .tool_registry
        .as_any()
        .downcast_ref::<clawseed_agent::tool_registry::DefaultToolRegistry>()
    else {
        return;
    };
    let mut old_servers: Vec<String> = Vec::new();
    for name in registry.all_tool_names() {
        if let Some(entry) = registry.get_entry(&name)
            && let ToolSource::Mcp { server } = entry.source
            && !old_servers.contains(&server)
        {
            old_servers.push(server);
        }
    }
    for server in old_servers {
        registry.unregister_by_source(&ToolSource::Mcp { server });
    }
    for (tool, source) in new_tools {
        if !registry.register_arc(Arc::clone(tool), source.clone()) {
            tracing::warn!(
                tool = %tool.name(),
                source = ?source,
                "MCP tool name conflicts with an existing gateway tool"
            );
        }
    }
}

/// Reconnect all configured MCP servers and swap the shared tool bundle.
///
/// Does not bump `tools_epoch`: existing agent sessions keep their current
/// tool list and prompt prefix; new connections pick up the new generation.
pub async fn reload_mcp(state: &AppState) -> anyhow::Result<Arc<McpRegistry>> {
    let _guard = state.maintenance_lock.lock().await;
    let config = state.config.lock().clone();
    let registry = connect_from_config(&config.mcp, &config.workspace_dir).await?;
    let new_tools = registry.build_tools();
    sync_global_tool_registry(state, &new_tools);
    {
        let mut bundle = state.shared_builtin_tools.write();
        let mut sources = state.shared_tool_sources.write();
        let (tools, new_sources) = replace_shared_mcp_tools(&bundle, &sources, &new_tools);
        *bundle = tools.into();
        *sources = new_sources;
    }
    *state.mcp_registry.write() = Arc::clone(&registry);
    let _ = state.event_tx.send(serde_json::json!({
        "type": "mcp_reloaded",
        "servers": registry.server_count(),
        "tools": new_tools.len(),
    }));
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockTool(&'static str);

    #[async_trait::async_trait]
    impl Tool for MockTool {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: serde_json::Value,
            _ctx: &dyn clawseed_api::tool_context::ToolContext,
        ) -> anyhow::Result<clawseed_api::tool::ToolResult> {
            Ok(clawseed_api::tool::ToolResult {
                media: Vec::new(),
                success: true,
                output: "ok".into(),
                error: None,
                presentation: None,
            })
        }
    }

    #[test]
    fn replace_keeps_non_mcp_tools_and_replaces_mcp_tools() {
        let builtin: Arc<dyn Tool> = Arc::new(MockTool("file_read"));
        let plugin: Arc<dyn Tool> = Arc::new(MockTool("p__one"));
        let old_mcp: Arc<dyn Tool> = Arc::new(MockTool("mcp__old__tool"));
        let new_mcp: Arc<dyn Tool> = Arc::new(MockTool("mcp__new__tool"));
        let current = vec![builtin.clone(), plugin.clone(), old_mcp];
        let mut sources = HashMap::new();
        sources.insert(
            "p__one".into(),
            ToolSource::Plugin {
                plugin_id: "p".into(),
            },
        );
        sources.insert(
            "mcp__old__tool".into(),
            ToolSource::Mcp {
                server: "old".into(),
            },
        );
        let registered = vec![(
            new_mcp.clone(),
            ToolSource::Mcp {
                server: "new".into(),
            },
        )];
        let (tools, sources) = replace_shared_mcp_tools(&current, &sources, &registered);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
        assert_eq!(names, vec!["file_read", "p__one", "mcp__new__tool"]);
        assert!(!sources.contains_key("mcp__old__tool"));
        assert_eq!(
            sources["mcp__new__tool"],
            ToolSource::Mcp {
                server: "new".into()
            }
        );
        assert_eq!(
            sources["p__one"],
            ToolSource::Plugin {
                plugin_id: "p".into()
            }
        );
    }
}
