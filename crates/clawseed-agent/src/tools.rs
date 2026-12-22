//! Tools module stub — re-exports from clawseed-tools.
//!
//! The gateway references `clawseed_agent::tools::CanvasStore` and
//! `clawseed_agent::tools::all_tools_with_runtime` etc.
//! CanvasStore lives in clawseed-tools; the rest are stubs.

// Re-export CanvasStore from clawseed-tools
pub use clawseed_tools::canvas::CanvasStore;

use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use std::sync::Arc;

/// Wire built-in tools from clawseed_tools into the gateway.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn all_tools_with_runtime(
    _config: Arc<clawseed_config::schema::Config>,
    _security: &crate::security::SecurityPolicy,
    _runtime: Box<dyn std::any::Any>,
    _memory: Arc<dyn clawseed_api::memory_traits::Memory>,
    _composio_key: Option<&str>,
    _composio_entity_id: Option<&str>,
    _browser_config: &clawseed_config::schema::Config,
    _http_request_config: &clawseed_config::schema::Config,
    _web_fetch_config: &clawseed_config::schema::Config,
    workspace_dir: &std::path::Path,
    _agents: &clawseed_config::schema::Config,
    _api_key: Option<&str>,
    _cfg: &clawseed_config::schema::Config,
    _canvas_store: Option<CanvasStore>,
    background_event_sink: Option<clawseed_tools::background::BackgroundEventSink>,
    ask_user_handler: Option<Arc<dyn clawseed_tools::ask_user::AskUserHandler>>,
) -> (
    Vec<Box<dyn Tool>>,
    Option<Arc<parking_lot::RwLock<Vec<Arc<dyn DynTool>>>>>,
    Option<Arc<parking_lot::RwLock<Vec<Arc<dyn clawseed_api::channel::Channel>>>>>,
    Option<Arc<parking_lot::RwLock<Vec<Arc<dyn DynTool>>>>>,
    Option<Arc<parking_lot::RwLock<Vec<Arc<dyn DynTool>>>>>,
    Option<Arc<parking_lot::RwLock<Vec<Arc<dyn DynTool>>>>>,
) {
    let tools = clawseed_tools::registry::all_tools_with_runtime(
        workspace_dir.to_path_buf(),
        &_config,
        _memory,
        background_event_sink,
        ask_user_handler,
    );
    (tools, None, None, None, None, None)
}

/// Dynamic tool trait (object-safe version for Arc usage).
pub trait DynTool: Tool + Send + Sync {}
impl<T: Tool + Send + Sync> DynTool for T {}

pub use crate::mcp::{McpRegistry, McpToolWrapper};

/// Arc tool reference stub.
pub struct ArcToolRef(pub Arc<dyn DynTool>);

#[async_trait::async_trait]
impl Tool for ArcToolRef {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn description(&self) -> &str {
        self.0.description()
    }
    fn parameters_schema(&self) -> serde_json::Value {
        self.0.parameters_schema()
    }
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &dyn ToolContext,
    ) -> anyhow::Result<ToolResult> {
        self.0.execute(args, ctx).await
    }
}

/// CLI tool discovery stub.
pub mod cli_discovery {
    pub fn discover_cli_tools(_extra: &[&str], _exclude: &[&str]) -> Vec<serde_json::Value> {
        Vec::new()
    }
}

/// Claude Code runner stub.
pub mod claude_code_runner {
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    pub struct ClaudeCodeHookEvent {
        pub session_id: String,
        pub event_type: String,
        pub tool_name: Option<String>,
        pub summary: Option<String>,
    }
}
