//! A2A (Agent2Agent) client configuration.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// A2A client configuration (`[a2a]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aConfig {
    /// Whether A2A tools are registered and outbound A2A calls are allowed.
    #[serde(default)]
    pub enabled: bool,
    /// Default timeout for discovery and non-streaming management calls.
    #[serde(default = "default_timeout_secs")]
    pub default_timeout_secs: u64,
    /// Maximum concurrent remote tasks admitted by local orchestration.
    #[serde(default = "default_max_concurrent_tasks")]
    pub max_concurrent_tasks: usize,
    /// Maximum nested delegation depth accepted from remote agents.
    #[serde(default = "default_max_delegation_depth")]
    pub max_delegation_depth: u32,
    /// Maximum artifact size accepted from a remote agent, in bytes.
    #[serde(default = "default_max_artifact_bytes")]
    pub max_artifact_bytes: usize,
    /// Maximum JSON/SSE response bytes read from a remote agent.
    #[serde(default = "default_max_response_bytes")]
    pub max_response_bytes: usize,
    /// Optional outbound host allowlist. Empty allows any http(s) host.
    /// Supports exact hosts and `*.example.com` suffixes.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// Deprecated compatibility field. Hosts are no longer classified as
    /// public/private; this list is parsed but no longer gates outbound A2A
    /// access. Cloud metadata hosts remain blocked regardless.
    #[serde(default)]
    pub allow_private_hosts: Vec<String>,
    /// Configured remote agents.
    #[serde(default)]
    pub agents: Vec<A2aAgentConfig>,
    /// Named outbound auth profiles. Values are references to secrets, never
    /// inline credentials.
    #[serde(default)]
    pub auth_profiles: HashMap<String, A2aAuthProfileConfig>,
    /// Server-side Agent Card and exposure defaults (`[a2a.server]`).
    #[serde(default)]
    pub server: A2aServerConfig,
}

/// Server-side Agent Card configuration (`[a2a.server]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aServerConfig {
    /// Human-readable agent name published in the Agent Card.
    #[serde(default = "default_server_name")]
    pub name: String,
    /// Agent description published in the Agent Card.
    #[serde(default = "default_server_description")]
    pub description: String,
    /// Preferred public JSON-RPC interface URL. CLI `--public-url` overrides.
    #[serde(default)]
    pub public_url: Option<String>,
    /// Environment variable holding an optional bearer token. CLI
    /// `--token-env` overrides.
    #[serde(default)]
    pub token_env: Option<String>,
    /// Skills published in the Agent Card. Empty uses the default `assistant`
    /// skill.
    #[serde(default)]
    pub skills: Vec<A2aServerSkillConfig>,
    /// Maximum number of concurrently active (non-terminal) A2A tasks. New
    /// tasks are rejected with JSON-RPC -32000 when the limit is reached.
    #[serde(default = "default_server_max_concurrent_tasks")]
    pub max_concurrent_tasks: usize,
    /// Maximum execution time for one A2A task in seconds.
    #[serde(default = "default_server_max_task_secs")]
    pub max_task_secs: u64,
    /// Maximum HTTP JSON-RPC request body size in bytes.
    #[serde(default = "default_server_max_request_bytes")]
    pub max_request_bytes: usize,
    /// Retention for terminal server tasks, in days (pruned at startup).
    #[serde(default = "default_server_task_retention_days")]
    pub task_retention_days: u64,
}

fn default_server_max_concurrent_tasks() -> usize {
    2
}

fn default_server_max_task_secs() -> u64 {
    900
}

fn default_server_max_request_bytes() -> usize {
    2_000_000
}

fn default_server_task_retention_days() -> u64 {
    7
}

fn default_server_name() -> String {
    "ClawSeed Agent".to_string()
}

fn default_server_description() -> String {
    "Local ClawSeed agent runtime exposed over A2A".to_string()
}

impl Default for A2aServerConfig {
    fn default() -> Self {
        Self {
            name: default_server_name(),
            description: default_server_description(),
            public_url: None,
            token_env: None,
            skills: Vec::new(),
            max_concurrent_tasks: default_server_max_concurrent_tasks(),
            max_task_secs: default_server_max_task_secs(),
            max_request_bytes: default_server_max_request_bytes(),
            task_retention_days: default_server_task_retention_days(),
        }
    }
}

/// One skill published by the A2A server (`[[a2a.server.skills]]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct A2aServerSkillConfig {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default)]
    pub input_modes: Vec<String>,
    #[serde(default)]
    pub output_modes: Vec<String>,
    /// Execution handler for this skill. `None` or `local_agent` runs the
    /// local ClawSeed agent; other handlers are reserved for future plugins.
    #[serde(default)]
    pub handler: Option<String>,
    /// ClawSeed persona name resolved when this skill executes.
    #[serde(default)]
    pub persona: Option<String>,
    /// Workspace-relative subdirectory (under `workspace_dir`) used as this
    /// skill's tool workspace. Absolute paths and `..` are rejected.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Optional tool allowlist overlay for this skill. When non-empty it
    /// narrows the effective persona/global allowlist.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Optional tool denylist additions for this skill.
    #[serde(default)]
    pub denied_tools: Vec<String>,
}

fn default_timeout_secs() -> u64 {
    60
}

fn default_max_concurrent_tasks() -> usize {
    2
}

fn default_max_delegation_depth() -> u32 {
    1
}

fn default_max_artifact_bytes() -> usize {
    10_485_760
}

fn default_max_response_bytes() -> usize {
    2_000_000
}

impl Default for A2aConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_timeout_secs: default_timeout_secs(),
            max_concurrent_tasks: default_max_concurrent_tasks(),
            max_delegation_depth: default_max_delegation_depth(),
            max_artifact_bytes: default_max_artifact_bytes(),
            max_response_bytes: default_max_response_bytes(),
            allowed_domains: Vec::new(),
            allow_private_hosts: Vec::new(),
            agents: Vec::new(),
            auth_profiles: HashMap::new(),
            server: A2aServerConfig::default(),
        }
    }
}

/// One remote A2A agent entry (`[[a2a.agents]]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aAgentConfig {
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Agent Card URL or base URL. Base URLs resolve to
    /// `/.well-known/agent-card.json`.
    pub agent_card_url: String,
    /// Trust level label: `personal`, `organization`, or `public`.
    #[serde(default = "default_trust_level")]
    pub trust_level: String,
    /// Allowed remote skill ids. Empty denies every skill; `*` allows all.
    #[serde(default)]
    pub allowed_skills: Vec<String>,
    /// Optional auth profile name from `[a2a.auth_profiles]`.
    #[serde(default)]
    pub auth_profile: Option<String>,
    /// Maximum duration for a task sent to this agent.
    #[serde(default = "default_max_task_secs")]
    pub max_task_secs: u64,
}

fn default_trust_level() -> String {
    "personal".to_string()
}

fn default_max_task_secs() -> u64 {
    900
}

impl Default for A2aAgentConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            agent_card_url: String::new(),
            trust_level: default_trust_level(),
            allowed_skills: Vec::new(),
            auth_profile: None,
            max_task_secs: default_max_task_secs(),
        }
    }
}

/// One named auth profile (`[a2a.auth_profiles.<name>]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A2aAuthProfileConfig {
    /// `bearer` or `api_key` in the first implementation.
    #[serde(default = "default_auth_kind")]
    pub kind: String,
    /// Environment variable (or secret-store reference) holding the token.
    #[serde(default)]
    pub token_env: Option<String>,
    /// Header name for `api_key`; ignored for `bearer`.
    #[serde(default)]
    pub header: Option<String>,
}

fn default_auth_kind() -> String {
    "bearer".to_string()
}

impl Default for A2aAuthProfileConfig {
    fn default() -> Self {
        Self {
            kind: default_auth_kind(),
            token_env: None,
            header: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_disabled_and_empty() {
        let config = A2aConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.default_timeout_secs, 60);
        assert_eq!(config.max_concurrent_tasks, 2);
        assert_eq!(config.max_delegation_depth, 1);
        assert!(config.agents.is_empty());
        assert!(config.auth_profiles.is_empty());
        assert_eq!(config.server.name, "ClawSeed Agent");
        assert!(config.server.skills.is_empty());
    }

    #[test]
    fn parses_server_card_configuration() {
        let parsed: A2aConfig = toml::from_str(
            r#"
[server]
name = "Workstation Agent"
description = "Runs tasks on Windows"
public_url = "https://win.example/a2a"
token_env = "CLAWSEED_A2A_TOKEN"

[[server.skills]]
id = "shell"
name = "Shell"
description = "Run commands"
tags = ["windows"]

[[server.skills]]
id = "files"
description = "Read and write files"
"#,
        )
        .unwrap();
        assert_eq!(parsed.server.name, "Workstation Agent");
        assert_eq!(parsed.server.skills.len(), 2);
        assert_eq!(parsed.server.skills[0].id, "shell");
        assert!(parsed.server.skills[1].name.is_empty());
        assert_eq!(parsed.server.max_concurrent_tasks, 2);
        assert_eq!(parsed.server.max_task_secs, 900);
        assert_eq!(parsed.server.max_request_bytes, 2_000_000);
        assert_eq!(parsed.server.task_retention_days, 7);
    }

    #[test]
    fn parses_server_limits() {
        let parsed: A2aConfig = toml::from_str(
            r#"
[server]
max_concurrent_tasks = 4
max_task_secs = 120
max_request_bytes = 65536
task_retention_days = 3
"#,
        )
        .unwrap();
        assert_eq!(parsed.server.max_concurrent_tasks, 4);
        assert_eq!(parsed.server.max_task_secs, 120);
        assert_eq!(parsed.server.max_request_bytes, 65536);
        assert_eq!(parsed.server.task_retention_days, 3);
    }

    #[test]
    fn parses_skill_execution_profiles() {
        let parsed: A2aConfig = toml::from_str(
            r#"
[[server.skills]]
id = "code_edit"
description = "Edit code"
handler = "local_agent"
persona = "coder"
workspace = "projects/demo"
allowed_tools = ["file_read", "file_edit"]
denied_tools = ["shell"]
"#,
        )
        .unwrap();
        let skill = &parsed.server.skills[0];
        assert_eq!(skill.handler.as_deref(), Some("local_agent"));
        assert_eq!(skill.persona.as_deref(), Some("coder"));
        assert_eq!(skill.workspace.as_deref(), Some("projects/demo"));
        assert_eq!(skill.allowed_tools, vec!["file_read", "file_edit"]);
        assert_eq!(skill.denied_tools, vec!["shell"]);
    }

    #[test]
    fn parses_agent_and_auth_profile_blocks() {
        let parsed: A2aConfig = toml::from_str(
            r#"
enabled = true
max_concurrent_tasks = 4

[[agents]]
id = "desktop-1"
name = "Workstation"
agent_card_url = "https://desktop.example/.well-known/agent-card.json"
trust_level = "personal"
allowed_skills = ["code_edit"]
auth_profile = "desktop-bearer"

[auth_profiles.desktop-bearer]
kind = "bearer"
token_env = "CLAWSEED_A2A_DESKTOP_TOKEN"
"#,
        )
        .unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.max_concurrent_tasks, 4);
        assert_eq!(parsed.agents.len(), 1);
        assert_eq!(parsed.agents[0].id, "desktop-1");
        assert_eq!(parsed.agents[0].allowed_skills, vec!["code_edit"]);
        assert_eq!(
            parsed.auth_profiles["desktop-bearer"].token_env.as_deref(),
            Some("CLAWSEED_A2A_DESKTOP_TOKEN")
        );
    }
}
