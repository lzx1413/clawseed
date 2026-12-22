//! Runtime A2A tool synchronization for the gateway.
//!
//! A2A tools are rebuilt from the live `[a2a]` configuration when agents are
//! added, patched, refreshed, or removed through the management API, then
//! swapped into the shared tool bundle and live connections at their next turn
//! boundary (same epoch mechanism as plugin reloads).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use clawseed_api::tool::Tool;
use clawseed_api::tool_registry::ToolSource;
use clawseed_config::schema::{A2aConfig, Config};

use crate::AppState;

pub(crate) const A2A_TOOL_NAMES: [&str; 4] = [
    clawseed_a2a::A2A_LIST_AGENTS_TOOL,
    clawseed_a2a::A2A_CALL_TOOL,
    clawseed_a2a::A2A_TASK_STATUS_TOOL,
    clawseed_a2a::A2A_TASK_CANCEL_TOOL,
];

pub(crate) fn is_a2a_tool_name(name: &str) -> bool {
    A2A_TOOL_NAMES.contains(&name)
}

pub(crate) fn build_a2a_tools(config: &A2aConfig) -> Vec<Arc<dyn Tool>> {
    clawseed_a2a::a2a_tools(config)
        .into_iter()
        .map(Arc::from)
        .collect()
}

/// Remove A2A tools from a raw tool list built by the registry so the gateway
/// can register them with `ToolSource::A2a` instead of `BuiltIn`.
pub(crate) fn strip_a2a_tools(tools: &mut Vec<Box<dyn Tool>>) {
    tools.retain(|tool| !is_a2a_tool_name(tool.name()));
}

/// Replace the gateway's A2A tools with a fresh set built from `config.a2a`.
/// Bumps `tools_epoch` so live WebSocket agents refresh at the next turn.
pub(crate) fn sync_a2a_tools(state: &AppState, config: &Config) {
    let tools = build_a2a_tools(&config.a2a);
    if let Some(reg) = state
        .tool_registry
        .as_any()
        .downcast_ref::<clawseed_agent::tool_registry::DefaultToolRegistry>()
    {
        reg.unregister_by_source(&ToolSource::A2a);
        for tool in &tools {
            if !reg.register_arc(Arc::clone(tool), ToolSource::A2a) {
                tracing::warn!(
                    tool = tool.name(),
                    "A2A tool name conflicts with an existing tool"
                );
            }
        }
    } else {
        tracing::warn!(
            "A2A tool sync skipped: gateway tool registry does not support source replacement"
        );
    }

    {
        let mut bundle = state.shared_builtin_tools.write();
        let mut sources = state.shared_tool_sources.write();
        let mut new_bundle: Vec<Arc<dyn Tool>> = bundle
            .iter()
            .filter(|tool| !is_a2a_tool_name(tool.name()))
            .cloned()
            .collect();
        let mut new_sources: HashMap<String, ToolSource> = sources
            .iter()
            .filter(|(name, _)| !is_a2a_tool_name(name))
            .map(|(name, source)| (name.clone(), source.clone()))
            .collect();
        for tool in &tools {
            new_sources.insert(tool.name().to_string(), ToolSource::A2a);
            new_bundle.push(Arc::clone(tool));
        }
        *bundle = new_bundle.into();
        *sources = new_sources;
    }

    state.tools_epoch.fetch_add(1, Ordering::Release);
    let tool_names: Vec<&str> = tools.iter().map(|tool| tool.name()).collect();
    let _ = state.event_tx.send(serde_json::json!({
        "type": "a2a_tools_updated",
        "tool_names": tool_names,
    }));
    if let Err(error) = crate::a2a_runtime::A2aTaskRuntime::ensure(state) {
        tracing::warn!(%error, "A2A task runtime refresh failed");
    }
}
