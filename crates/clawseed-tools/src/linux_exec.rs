//! Linux runtime compatibility tools.
//!
//! Tool schema and dispatch live here; the tawcroot/PRoot runtime engine is a
//! platform adapter in `platform::linux`.

use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

use crate::command::{CommandBackend, CommandRuntime};

const DEFAULT_TIMEOUT_SECS: u64 = 60;

pub struct LinuxExecTool {
    runtime: Arc<CommandRuntime>,
    runtime_dir: Option<PathBuf>,
}

impl Default for LinuxExecTool {
    fn default() -> Self {
        Self {
            runtime: CommandRuntime::standard(),
            runtime_dir: None,
        }
    }
}

impl LinuxExecTool {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn with_runtime_dir(runtime_dir: PathBuf) -> Self {
        Self {
            runtime_dir: Some(runtime_dir),
            ..Self::default()
        }
    }
}

#[async_trait]
impl Tool for LinuxExecTool {
    fn name(&self) -> &str {
        "linux_exec"
    }

    fn description(&self) -> &str {
        "Compatibility alias for shell with the Linux runtime backend; prefer shell for new calls"
    }

    fn parameters_schema(&self) -> Value {
        let mut schema =
            crate::command::command_schema(&self.runtime, crate::command::MAX_SYNC_TIMEOUT_SECS);
        schema["properties"]
            .as_object_mut()
            .unwrap()
            .remove("backend");
        schema
    }

    async fn execute(&self, mut args: Value, ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        if !args.is_object() {
            return Ok(crate::command::failure("command_required"));
        }
        if args.get("backend").is_some_and(|value| value != "linux") {
            return Ok(crate::command::failure(
                "linux_exec always uses the linux backend",
            ));
        }
        args["backend"] = Value::String("linux".into());
        crate::command::execute_sync(
            args,
            ctx,
            &self.runtime,
            &CommandBackend::linux(),
            DEFAULT_TIMEOUT_SECS,
            self.runtime_dir.clone(),
        )
        .await
    }
}

#[derive(Default)]
pub struct RuntimeStatusTool {
    runtime_dir: Option<PathBuf>,
}

impl RuntimeStatusTool {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl Tool for RuntimeStatusTool {
    fn name(&self) -> &str {
        "runtime_status"
    }

    fn description(&self) -> &str {
        "Check whether the Linux runtime is ready and which bundled tools and versions its active manifest lists, such as Python, Node.js or Git."
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({"type": "object", "properties": {}})
    }

    async fn execute(&self, _args: Value, _ctx: &dyn ToolContext) -> anyhow::Result<ToolResult> {
        match crate::platform::linux::runtime_status(self.runtime_dir.clone()) {
            Ok(status) => Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: status,
                error: None,
                presentation: None,
            }),
            Err(error) => Ok(ToolResult {
                media: Vec::new(),
                success: false,
                output: "not_ready".to_string(),
                error: Some(error),
                presentation: None,
            }),
        }
    }
}
