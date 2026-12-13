//! Tools for scaffolding and validating local CETP plugins.

use crate::plugins::{PluginManifest, valid_plugin_id, validate_plugin_root};
use anyhow::Result;
use async_trait::async_trait;
use clawseed_api::tool::{Tool, ToolResult};
use clawseed_api::tool_context::ToolContext;
use clawseed_config::schema::PluginsConfig;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Deserialize, Serialize)]
struct PluginToolInput {
    name: String,
    description: String,
    #[serde(default = "default_parameters")]
    parameters: Value,
}

fn default_parameters() -> Value {
    serde_json::json!({"type": "object", "properties": {}, "additionalProperties": false})
}

pub struct PluginCreateTool;

impl PluginCreateTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for PluginCreateTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for PluginCreateTool {
    fn name(&self) -> &str {
        "plugin_create"
    }

    fn description(&self) -> &str {
        "Create a Python or Node.js CETP plugin scaffold in the workspace"
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "plugin_id": {"type": "string", "description": "Stable lowercase plugin ID"},
                "language": {"type": "string", "enum": ["python", "node"]},
                "description": {"type": "string"},
                "tools": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string"},
                            "description": {"type": "string"},
                            "parameters": {"type": "object"}
                        },
                        "required": ["name", "description"]
                    }
                },
                "overwrite": {"type": "boolean", "default": false},
                "workspace": {
                    "type": "string",
                    "enum": ["none", "read", "write", "fetch"],
                    "default": "none",
                    "description": "Workspace access. fetch mounts nothing and copies only allowlisted files per call; media=write also requires workspace=write"
                },
                "workspace_paths": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Glob allowlist required when workspace=fetch, e.g. docs/** or *.md. Empty denies every fetch"
                },
                "media": {
                    "type": "string",
                    "enum": ["none", "read", "write"],
                    "default": "none",
                    "description": "CETP v2 media access: read receives input media and writes to /out; write may also admit workspace files"
                }
            },
            "required": ["plugin_id", "language", "description"]
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        let plugin_id = args.get("plugin_id").and_then(Value::as_str).unwrap_or("");
        let language = args.get("language").and_then(Value::as_str).unwrap_or("");
        let description = args
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !valid_plugin_id(plugin_id) {
            return Ok(failure(
                "plugin_id must use lowercase letters, digits, '.', '_' or '-'",
            ));
        }
        if !matches!(language, "python" | "node") {
            return Ok(failure("language must be python or node"));
        }
        if description.trim().is_empty() {
            return Ok(failure("description is required"));
        }
        let tools = match args.get("tools") {
            None => vec![PluginToolInput {
                name: "hello".into(),
                description: "Return a greeting".into(),
                parameters: default_parameters(),
            }],
            Some(value) => match serde_json::from_value::<Vec<PluginToolInput>>(value.clone()) {
                Ok(tools) if !tools.is_empty() => tools,
                _ => return Ok(failure("tools must be a non-empty array")),
            },
        };
        for tool in &tools {
            if !valid_tool_name(&tool.name) || tool.description.trim().is_empty() {
                return Ok(failure(
                    "tool names must use lowercase letters, digits and '_' and descriptions are required",
                ));
            }
        }
        let workspace_permission = args
            .get("workspace")
            .and_then(Value::as_str)
            .unwrap_or("none");
        if !matches!(workspace_permission, "none" | "read" | "write" | "fetch") {
            return Ok(failure("workspace must be none, read, write or fetch"));
        }
        let workspace_paths: Vec<String> = args
            .get("workspace_paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        // An empty allowlist denies every fetch, so scaffolding such a plugin
        // would produce a tool that can never read anything.
        if workspace_permission == "fetch" && workspace_paths.is_empty() {
            return Ok(failure(
                "workspace=fetch requires workspace_paths, e.g. [docs/**, *.md]",
            ));
        }
        if workspace_permission != "fetch" && !workspace_paths.is_empty() {
            return Ok(failure("workspace_paths requires workspace=fetch"));
        }
        let media_permission = args.get("media").and_then(Value::as_str).unwrap_or("none");
        if !matches!(media_permission, "none" | "read" | "write") {
            return Ok(failure("media must be none, read or write"));
        }
        // Admitting a workspace file as media requires write access to the
        // workspace mount as well, otherwise the declaration can never succeed.
        if media_permission == "write" && workspace_permission != "write" {
            return Ok(failure(
                "media=write also requires workspace=write so the plugin can declare workspace files",
            ));
        }
        let root = ctx
            .workspace_dir()
            .join(".clawseed/plugins")
            .join(plugin_id);
        if root.exists() {
            let overwrite = args
                .get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !overwrite {
                return Ok(failure(
                    "plugin already exists; pass overwrite=true to replace it",
                ));
            }
        }
        tokio::fs::create_dir_all(&root).await?;
        let entry_name = if language == "python" {
            "plugin.py"
        } else {
            "plugin.js"
        };
        let mut manifest = serde_json::json!({
            "schema_version": 1,
            "plugin_id": plugin_id,
            "name": plugin_id,
            "version": "0.1.0",
            "description": description,
            "entry": entry_name,
            "protocol": {"versions": [2], "transport": "stdio"},
            "runtime": {"language": language, "components": [language]},
            "permissions": {
                "workspace": workspace_permission,
                "media": media_permission,
                "network": "deny",
                "environment": []
            },
            "limits": {
                "startup_timeout_ms": 5000,
                "request_timeout_ms": 30000,
                "max_concurrent_requests": 1,
                "max_output_bytes": 1048576
            }
        });
        // Media access is an explicit opt-in to the CETP v2 media schema; a
        // plain-text plugin omits the field entirely.
        if media_permission != "none" {
            manifest["media_contract"] = serde_json::json!(2);
        }
        if workspace_permission == "fetch" {
            manifest["permissions"]["workspace_paths"] = serde_json::json!(workspace_paths);
        }
        let manifest_path = root.join("manifest.json");
        tokio::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?).await?;
        let entry_path = root.join(entry_name);
        let entry = if language == "python" {
            python_template(plugin_id, &tools)?
        } else {
            node_template(plugin_id, &tools)?
        };
        tokio::fs::write(&entry_path, entry).await?;
        tokio::fs::write(
            root.join("README.md"),
            readme(plugin_id, language, media_permission),
        )
        .await?;
        let mut output = format!(
            "Created {language} plugin at {}.\nFiles:\n- .clawseed/plugins/{plugin_id}/manifest.json\n- .clawseed/plugins/{plugin_id}/{entry_name}\n- .clawseed/plugins/{plugin_id}/README.md",
            root.display()
        );
        // Hot reload: when the host manages plugins (the gateway), load the
        // new code now and admit this plugin's tools to the calling persona,
        // so the next turn can use them without a restart.
        match ctx.plugin_reload_hook() {
            Some(hook) => match hook.reload_and_admit(plugin_id).await {
                Ok(outcome) => {
                    let admission = match (&outcome.persona, outcome.admitted_tools.is_empty()) {
                        (Some(persona), false) => format!(
                            "admitted to persona {persona}: {}",
                            outcome.admitted_tools.join(", ")
                        ),
                        _ => "no new tools admitted (persona entry missing or tools already admitted)".to_string(),
                    };
                    output.push_str(&format!(
                        "\nLive reload: {} plugin tool(s) registered; {admission}. Tools are available from the next turn.",
                        outcome.registered_tools.len()
                    ));
                }
                Err(error) => {
                    output.push_str(&format!(
                        "\nLive reload failed: {error}. Restart the gateway/app to load the plugin."
                    ));
                }
            },
            None => output.push_str(
                "\nRestart the gateway/app to load the plugin, then admit its tools to the active persona.",
            ),
        }
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output,
            error: None,
            presentation: None,
        })
    }
}

pub struct PluginValidateTool;

impl PluginValidateTool {
    pub fn new() -> Self {
        Self
    }
}

/// Reports discovered plugin manifests without starting plugin processes.
pub struct PluginListTool {
    workspace_dir: PathBuf,
    config: PluginsConfig,
}

impl PluginListTool {
    pub fn new(workspace_dir: PathBuf, config: PluginsConfig) -> Self {
        Self {
            workspace_dir,
            config,
        }
    }
}

#[async_trait]
impl Tool for PluginListTool {
    fn name(&self) -> &str {
        "plugin_list"
    }

    fn description(&self) -> &str {
        "List local Python and Node.js plugins with manifest and load status"
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    async fn execute(&self, _args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        let workspace_dir = if ctx.home_dir().as_os_str().is_empty() {
            &self.workspace_dir
        } else {
            ctx.home_dir()
        };
        let mut roots = vec![workspace_dir.join(".clawseed/plugins")];
        roots.extend(self.config.extra_roots.iter().map(PathBuf::from));
        let mut entries = Vec::new();
        for root in roots {
            let Ok(mut directory) = tokio::fs::read_dir(&root).await else {
                continue;
            };
            while let Some(entry) = directory.next_entry().await? {
                let plugin_dir = entry.path();
                if !plugin_dir.is_dir() {
                    continue;
                }
                let manifest_path = plugin_dir.join("manifest.json");
                let manifest = match tokio::fs::read(&manifest_path)
                    .await
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<PluginManifest>(&bytes).ok())
                {
                    Some(manifest) => manifest,
                    None => continue,
                };
                let validation_error = manifest
                    .validate(&plugin_dir)
                    .err()
                    .map(|error| error.to_string());
                let enabled = self.config.enabled
                    && (self.config.allowed.is_empty()
                        || self
                            .config
                            .allowed
                            .iter()
                            .any(|id| id == &manifest.plugin_id))
                    && !self
                        .config
                        .denied
                        .iter()
                        .any(|id| id == &manifest.plugin_id)
                    && validation_error.is_none();
                entries.push(serde_json::json!({
                    "plugin_id": manifest.plugin_id,
                    "name": manifest.name,
                    "version": manifest.version,
                    "language": manifest.runtime.language,
                    "enabled": enabled,
                    "status": if validation_error.is_some() { "invalid" } else if enabled { "enabled" } else { "disabled" },
                    "validation_error": validation_error,
                }));
            }
        }
        Ok(ToolResult {
            media: Vec::new(),
            success: true,
            output: serde_json::to_string_pretty(&entries)?,
            error: None,
            presentation: None,
        })
    }
}

impl Default for PluginValidateTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for PluginValidateTool {
    fn name(&self) -> &str {
        "plugin_validate"
    }

    fn description(&self) -> &str {
        "Validate a local Python or Node.js plugin manifest and CETP handshake"
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {"plugin_id": {"type": "string"}},
            "required": ["plugin_id"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value, ctx: &dyn ToolContext) -> Result<ToolResult> {
        let plugin_id = args.get("plugin_id").and_then(Value::as_str).unwrap_or("");
        if !valid_plugin_id(plugin_id) {
            return Ok(failure("invalid plugin_id"));
        }
        let root = ctx.home_dir().join(".clawseed/plugins").join(plugin_id);
        match validate_plugin_root(&root, ctx.home_dir()).await {
            Ok((manifest, tools)) => Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: format!(
                    "Plugin '{}' is valid. language={}, version={}, tools={}",
                    manifest.plugin_id,
                    manifest.runtime.language,
                    manifest.version,
                    tools
                        .iter()
                        .map(|tool| tool.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                error: None,
                presentation: None,
            }),
            Err(error) => Ok(failure(format!("plugin validation failed: {error:#}"))),
        }
    }
}

fn failure(message: impl Into<String>) -> ToolResult {
    let message = message.into();
    ToolResult {
        media: Vec::new(),
        success: false,
        output: message.clone(),
        error: Some(message),
        presentation: None,
    }
}

fn valid_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Scaffold README. Media-enabled plugins get the CETP v2 media contract spelled
/// out, since the host no longer resolves plugin paths implicitly.
fn readme(plugin_id: &str, language: &str, media: &str) -> String {
    let mut text = format!(
        "# {plugin_id}\n\nCETP {language} plugin. Run `plugin_validate` after editing the entrypoint.\n"
    );
    text.push_str(
        r##"
The plugin process is resident. Hosts with plugin management (the gateway)
hot-reload it: `plugin_create` reloads automatically, and
`POST /api/plugins/reload` re-discovers plugins after manual edits. A reload
stops the resident process and starts the new code; live conversations pick up
changed tools at their next turn. Without hot reload (plain CLI), restart the
gateway/app after editing the entrypoint. `plugin_validate` re-reads the files
but does not reload the running process, so a passing validation does not prove
the live plugin already runs the new code. Loading respects
`[plugins].allowed`/`denied` and `max_loaded`; tool admission for the active
persona is still required (the gateway hook admits new tools to the calling
persona automatically). The model sees the tool as `<plugin_id>__<tool_name>`.

## Presentation blocks

`presentation` is optional and UI-only; only `output` reaches the model. Every
block carries `type`, and field names are strict: a missing or misspelled field
makes the host reject the whole result with `invalid plugin tool presentation`
without naming the field.

| `type` | Required fields | Optional fields |
| --- | --- | --- |
| `markdown` | `text` | none |
| `link` | `title`, `url` (HTTPS) | `description`, `source`, `thumbnail` |
| `search_results` | `query`, `items` | none |
| `profile` | `title`, `summary`, `profile_version`, `requires_confirmation`, `items`, `actions` | `plan_id`, `operation_id` |
| `media` | `kind`, `items` | `status`, `job_id`, `prompt`, `revised_prompt`, `error` |
| `file` | `items` | none |

`markdown` carries `text`, NOT `content`:

```json
{"type": "markdown", "text": "Done."}
```

`search_results` items require `title` and `url`; `id`, `description`, `source`
and `thumbnail` are optional, and `thumbnail` is a media reference object rather
than a URL string. `profile` items require `id` and `key`; actions require `id`,
`label`, `command` and `destructive`. Limits: 20 blocks, 20 media items per
block, 10 search results, 100 profile items, 16 KiB serialized. Legacy v1
`image`/`audio`/`video` blocks are rejected.
"##,
    );
    if media == "none" {
        text.push_str(
            "\nThis plugin is text-only. To return images, audio, video or documents, set\n\
             `permissions.media` to `read` or `write` and add `\"media_contract\": 2`.\n",
        );
        return text;
    }
    text.push_str(
        "\n## CETP v2 media contract\n\n\
         The manifest opts in with `\"media_contract\": 2` plus `permissions.media`;\n\
         without both, the host rejects any returned media.\n\n\
         Inputs arrive in `params.context.media` (there is no `attachments` field):\n\n\
         ```json\n\
         {\"output_dir\": \"/out/<call_id>\", \"media\": [{\"media_id\": \"med_...\", \"kind\": \"image\",\n\
           \"name\": \"cat.png\", \"mime_type\": \"image/png\", \"size_bytes\": 12345,\n\
           \"path\": \"/plugin/.clawseed-input/<call_id>/med_...\", \"excerpt\": null}]}\n\
         ```\n\n\
         - `path` is a temporary copy, removed when the call ends. It is `null` with\n\
           `unavailable_reason: \"too_large\"` for inputs over 32 MiB.\n\
         - Write generated files into `params.context.output_dir` (`/out/<call_id>`),\n\
           which is writable regardless of the workspace permission.\n\
         - Declare each output in the result's `media` array and reference its `key`\n\
           from a presentation v2 block; the host admits it and rewrites the key to\n\
           an opaque `media_id`.\n\n\
         ```json\n\
         {\"output\": \"generated cat.png\",\n\
          \"media\": [{\"key\": \"cat\", \"kind\": \"image\", \"root\": \"out\",\n\
                     \"path\": \"cat.png\", \"mime_type\": \"image/png\"}],\n\
          \"presentation\": {\"version\": 2, \"blocks\": [\n\
            {\"type\": \"media\", \"kind\": \"image\", \"items\": [{\"media_key\": \"cat\"}]}]}}\n\
         ```\n\n\
         Roots: `out` (this call's directory), `workspace` (requires `media=write`\n\
         and `workspace=write`). The plugin directory is read-only and cannot be an\n\
         output root. Paths must be relative, with no `..` and no symlinks. Inline\n\
         `data_base64` is limited to 8 MiB; `url` must be HTTPS and needs\n\
         `network=allow`. Only `output` reaches the model.\n",
    );
    text
}

fn python_template(plugin_id: &str, tools: &[PluginToolInput]) -> Result<String> {
    let tools = serde_json::to_string(tools)?;
    Ok(format!(
        r#"import json
import sys

PLUGIN_ID = {plugin_id:?}
TOOLS = json.loads({tools:?})

for line in sys.stdin:
    request = json.loads(line)
    method = request.get("method")
    if method == "negotiate":
        data = {{"selected_version": 2, "session_token": "local-session"}}
    elif method == "get_provider_info":
        data = {{"provider_id": PLUGIN_ID, "provider_name": PLUGIN_ID}}
    elif method == "list_tools":
        data = {{"revision": "tools-1", "tools": TOOLS}}
    elif method == "execute_tool":
        # CETP v2 media: inputs are in request["params"]["context"]["media"], and
        # generated files go to request["params"]["context"]["output_dir"].
        # Declare them in the result's "media" array (root="out", relative path).
        data = {{"tool_name": request["params"].get("tool_name"), "args": request["params"].get("args")}}
    else:
        print(json.dumps({{"id": request.get("id"), "status": "error", "error": {{"code": "METHOD_NOT_FOUND", "message": method}}}}), flush=True)
        continue
    print(json.dumps({{"id": request.get("id"), "status": "success", "data": data}}), flush=True)
"#
    ))
}

fn node_template(plugin_id: &str, tools: &[PluginToolInput]) -> Result<String> {
    let tools = serde_json::to_string(tools)?;
    Ok(format!(
        r#"const readline = require('readline');
const PLUGIN_ID = {plugin_id:?};
const TOOLS = {tools};
const input = readline.createInterface({{ input: process.stdin }});
input.on('line', (line) => {{
  const request = JSON.parse(line);
  const method = request.method;
  let data;
  if (method === 'negotiate') data = {{ selected_version: 2, session_token: 'local-session' }};
  else if (method === 'get_provider_info') data = {{ provider_id: PLUGIN_ID, provider_name: PLUGIN_ID }};
  else if (method === 'list_tools') data = {{ revision: 'tools-1', tools: TOOLS }};
  else if (method === 'execute_tool') {{
    // CETP v2 media: inputs are in request.params.context.media, and generated
    // files go to request.params.context.output_dir. Declare them in the
    // result's media array (root: 'out', relative path).
    data = {{ tool_name: request.params.tool_name, args: request.params.args }};
  }}
  else {{ process.stdout.write(JSON.stringify({{ id: request.id, status: 'error', error: {{ code: 'METHOD_NOT_FOUND', message: method }} }}) + '\n'); return; }}
  process.stdout.write(JSON.stringify({{ id: request.id, status: 'success', data }}) + '\n');
}});
"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::PluginManifest;
    use clawseed_api::plugin_reload::{PluginReloadHook, PluginReloadOutcome};
    use clawseed_api::tool_context::ToolContext;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use tempfile::tempdir;

    struct TestContext(PathBuf);

    impl ToolContext for TestContext {
        fn workspace_dir(&self) -> &Path {
            &self.0
        }
    }

    /// Context carrying a reload hook, mirroring the gateway's injection.
    struct HookContext(PathBuf, Option<Arc<dyn PluginReloadHook>>);

    impl ToolContext for HookContext {
        fn workspace_dir(&self) -> &Path {
            &self.0
        }
        fn plugin_reload_hook(&self) -> Option<Arc<dyn PluginReloadHook>> {
            self.1.clone()
        }
    }

    struct StubHook {
        fail: bool,
    }

    #[async_trait]
    impl PluginReloadHook for StubHook {
        async fn reload_and_admit(&self, plugin_id: &str) -> Result<PluginReloadOutcome> {
            if self.fail {
                anyhow::bail!("runtime unavailable");
            }
            let tool = format!("{plugin_id}__hello");
            Ok(PluginReloadOutcome {
                registered_tools: vec![tool.clone()],
                admitted_tools: vec![tool],
                persona: Some("default".into()),
            })
        }
    }

    #[tokio::test]
    async fn create_with_reload_hook_reports_live_admission() {
        let workspace = tempdir().unwrap();
        let context = HookContext(
            workspace.path().to_path_buf(),
            Some(Arc::new(StubHook { fail: false })),
        );
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.hook",
                    "language": "python",
                    "description": "Hooked scaffold"
                }),
                &context,
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        assert!(
            result
                .output
                .contains("Live reload: 1 plugin tool(s) registered"),
            "{}",
            result.output
        );
        assert!(
            result
                .output
                .contains("admitted to persona default: example.hook__hello"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("available from the next turn"),
            "{}",
            result.output
        );
    }

    #[tokio::test]
    async fn create_with_failing_hook_documents_restart_path() {
        let workspace = tempdir().unwrap();
        let context = HookContext(
            workspace.path().to_path_buf(),
            Some(Arc::new(StubHook { fail: true })),
        );
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.hookfail",
                    "language": "python",
                    "description": "Hooked scaffold"
                }),
                &context,
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        assert!(
            result
                .output
                .contains("Live reload failed: runtime unavailable"),
            "{}",
            result.output
        );
        assert!(
            result
                .output
                .contains("Restart the gateway/app to load the plugin"),
            "{}",
            result.output
        );
    }

    #[tokio::test]
    async fn create_without_hook_documents_restart_path() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.nohook",
                    "language": "python",
                    "description": "Plain scaffold"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        assert!(
            result
                .output
                .contains("Restart the gateway/app to load the plugin"),
            "{}",
            result.output
        );
        assert!(!result.output.contains("Live reload"), "{}", result.output);
    }

    #[tokio::test]
    async fn creates_python_plugin_scaffold() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.echo",
                    "language": "python",
                    "description": "Echo values"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(result.success);
        let root = workspace.path().join(".clawseed/plugins/example.echo");
        let manifest: PluginManifest =
            serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest.runtime.language, "python");
        assert!(root.join("plugin.py").is_file());
    }

    #[tokio::test]
    async fn rejects_plugin_overwrite_by_default() {
        let workspace = tempdir().unwrap();
        let context = TestContext(workspace.path().to_path_buf());
        let tool = PluginCreateTool::new();
        let args = serde_json::json!({
            "plugin_id": "example.echo",
            "language": "node",
            "description": "Echo values"
        });
        assert!(tool.execute(args.clone(), &context).await.unwrap().success);
        let result = tool.execute(args, &context).await.unwrap();
        assert!(!result.success);
        assert!(result.output.contains("already exists"));
    }

    #[tokio::test]
    async fn creates_node_plugin_scaffold() {
        let workspace = tempdir().unwrap();
        let context = TestContext(workspace.path().to_path_buf());
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.node",
                    "language": "node",
                    "description": "Node echo"
                }),
                &context,
            )
            .await
            .unwrap();
        assert!(result.success);
        assert!(
            workspace
                .path()
                .join(".clawseed/plugins/example.node/plugin.js")
                .is_file()
        );
    }

    /// Media-enabled scaffolds must declare the v2 contract and ship a README
    /// that documents it, and the manifest must pass the loader's validation.
    #[tokio::test]
    async fn media_scaffold_declares_v2_contract_and_documents_it() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.media",
                    "language": "python",
                    "description": "Generate images",
                    "workspace": "write",
                    "media": "write"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        let root = workspace.path().join(".clawseed/plugins/example.media");
        let raw = std::fs::read_to_string(root.join("manifest.json")).unwrap();
        assert!(raw.contains("\"media_contract\": 2"), "{raw}");
        assert!(raw.contains("\"media\": \"write\""), "{raw}");
        assert!(raw.contains("\"workspace\": \"write\""), "{raw}");

        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        for token in [
            "media_contract",
            "output_dir",
            "params.context.media",
            "/out/",
            "resident",
            "`text`",
            "invalid plugin tool presentation",
        ] {
            assert!(readme.contains(token), "README missing {token}");
        }
        assert!(!readme.contains("text-only"), "{readme}");

        let manifest: PluginManifest = serde_json::from_str(&raw).unwrap();
        manifest.validate(&root).unwrap();
    }

    #[tokio::test]
    async fn read_only_media_needs_no_workspace_permission() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.reader",
                    "language": "node",
                    "description": "Read input media",
                    "media": "read"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        let root = workspace.path().join(".clawseed/plugins/example.reader");
        let raw = std::fs::read_to_string(root.join("manifest.json")).unwrap();
        assert!(raw.contains("\"media_contract\": 2"), "{raw}");
        assert!(raw.contains("\"media\": \"read\""), "{raw}");
        assert!(raw.contains("\"workspace\": \"none\""), "{raw}");
        let manifest: PluginManifest = serde_json::from_str(&raw).unwrap();
        manifest.validate(&root).unwrap();
    }

    #[tokio::test]
    async fn plain_text_scaffold_omits_the_media_contract() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.plain",
                    "language": "python",
                    "description": "Text only",
                    "workspace": "read"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(result.success, "{}", result.output);
        let root = workspace.path().join(".clawseed/plugins/example.plain");
        let raw = std::fs::read_to_string(root.join("manifest.json")).unwrap();
        assert!(!raw.contains("media_contract"), "{raw}");
        assert!(raw.contains("\"media\": \"none\""), "{raw}");
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        assert!(readme.contains("text-only"), "{readme}");
        // Block shapes and reload semantics apply to text-only plugins too.
        for token in [
            "resident",
            "`text`",
            "invalid plugin tool presentation",
            "search_results",
        ] {
            assert!(readme.contains(token), "README missing {token}");
        }
        let manifest: PluginManifest = serde_json::from_str(&raw).unwrap();
        manifest.validate(&root).unwrap();
    }

    #[tokio::test]
    async fn writable_media_requires_a_writable_workspace() {
        let workspace = tempdir().unwrap();
        let result = PluginCreateTool::new()
            .execute(
                serde_json::json!({
                    "plugin_id": "example.bad",
                    "language": "python",
                    "description": "Invalid combination",
                    "workspace": "read",
                    "media": "write"
                }),
                &TestContext(workspace.path().to_path_buf()),
            )
            .await
            .unwrap();
        assert!(!result.success);
        assert!(
            result.output.contains("workspace=write"),
            "{}",
            result.output
        );
        // Rejected before anything was scaffolded.
        assert!(
            !workspace
                .path()
                .join(".clawseed/plugins/example.bad")
                .exists()
        );
    }

    #[tokio::test]
    async fn rejects_unknown_permission_values() {
        let workspace = tempdir().unwrap();
        let context = TestContext(workspace.path().to_path_buf());
        for (field, value) in [("media", "sometimes"), ("workspace", "maybe")] {
            let mut args = serde_json::json!({
                "plugin_id": "example.badvalue",
                "language": "python",
                "description": "Invalid permission"
            });
            args[field] = serde_json::json!(value);
            let result = PluginCreateTool::new()
                .execute(args, &context)
                .await
                .unwrap();
            assert!(!result.success, "{field}={value} should be rejected");
            assert!(
                result.output.contains(&format!("{field} must be")),
                "{}",
                result.output
            );
        }
        assert!(
            !workspace
                .path()
                .join(".clawseed/plugins/example.badvalue")
                .exists()
        );
    }
}
