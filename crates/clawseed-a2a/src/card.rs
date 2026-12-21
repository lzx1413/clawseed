//! Agent Card parsing, validation, and interface selection.

use std::collections::{HashMap, HashSet};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::A2aError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCard {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub supported_interfaces: Vec<AgentInterface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<AgentProvider>,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documentation_url: Option<String>,
    #[serde(default)]
    pub capabilities: AgentCapabilities,
    #[serde(default)]
    pub security_schemes: HashMap<String, Value>,
    #[serde(default, alias = "security", skip_serializing_if = "Vec::is_empty")]
    pub security_requirements: Vec<Value>,
    #[serde(default)]
    pub default_input_modes: Vec<String>,
    #[serde(default)]
    pub default_output_modes: Vec<String>,
    #[serde(default)]
    pub skills: Vec<AgentSkill>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signatures: Vec<AgentCardSignature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

impl AgentCard {
    /// Validate required fields, interface URLs, and skill identifiers.
    pub fn validate(&self) -> Result<(), A2aError> {
        if self.name.trim().is_empty() {
            return Err(A2aError::InvalidCard("name is required".into()));
        }
        if self.version.trim().is_empty() {
            return Err(A2aError::InvalidCard("version is required".into()));
        }
        if self.supported_interfaces.is_empty() {
            return Err(A2aError::InvalidCard(
                "supportedInterfaces is required and must not be empty".into(),
            ));
        }
        for interface in &self.supported_interfaces {
            if interface.protocol_binding.trim().is_empty() {
                return Err(A2aError::InvalidCard(
                    "interface protocolBinding is required".into(),
                ));
            }
            if interface.protocol_version.trim().is_empty() {
                return Err(A2aError::InvalidCard(
                    "interface protocolVersion is required".into(),
                ));
            }
            let url = Url::parse(&interface.url)
                .map_err(|err| A2aError::InvalidCard(format!("invalid interface URL: {err}")))?;
            if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                return Err(A2aError::InvalidCard(format!(
                    "interface URL must be absolute http(s): {}",
                    interface.url
                )));
            }
        }
        let mut skill_ids = HashSet::new();
        for skill in &self.skills {
            if skill.id.trim().is_empty() {
                return Err(A2aError::InvalidCard("skill id is required".into()));
            }
            if !skill_ids.insert(skill.id.as_str()) {
                return Err(A2aError::InvalidCard(format!(
                    "duplicate skill id: {}",
                    skill.id
                )));
            }
        }
        Ok(())
    }

    /// Select the first preferred JSON-RPC interface matching `version`
    /// (major.minor comparison as required by the A2A spec).
    pub fn jsonrpc_interface(&self, version: &str) -> Result<&AgentInterface, A2aError> {
        let mut saw_jsonrpc = false;
        let mut seen_versions = Vec::new();
        for interface in &self.supported_interfaces {
            if !interface.protocol_binding.eq_ignore_ascii_case("JSONRPC") {
                continue;
            }
            saw_jsonrpc = true;
            seen_versions.push(interface.protocol_version.clone());
            if versions_match(&interface.protocol_version, version) {
                return Ok(interface);
            }
        }
        if !saw_jsonrpc {
            Err(A2aError::UnsupportedBinding(
                "agent card has no JSONRPC interface".into(),
            ))
        } else {
            Err(A2aError::UnsupportedVersion(format!(
                "client supports {version}; card declares JSONRPC versions: {}",
                seen_versions.join(", ")
            )))
        }
    }

    pub fn skill(&self, skill_id: &str) -> Option<&AgentSkill> {
        self.skills.iter().find(|skill| skill.id == skill_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentInterface {
    pub url: String,
    pub protocol_binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    pub protocol_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AgentProvider {
    #[serde(default)]
    pub organization: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub push_notifications: bool,
    #[serde(default)]
    pub extensions: Vec<Value>,
    #[serde(default)]
    pub extended_agent_card: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkill {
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
    #[serde(default, alias = "security")]
    pub security_requirements: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCardSignature {
    pub protected: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<Value>,
}

/// Resolve an Agent Card URL: explicit `.json` URLs are used as-is; a base
/// URL resolves to `/.well-known/agent-card.json`.
pub fn resolve_card_url(input: &str) -> Result<Url, A2aError> {
    let url = Url::parse(input.trim()).map_err(|err| A2aError::InvalidUrl(err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(A2aError::InvalidUrl(format!(
            "expected absolute http(s) URL: {input}"
        )));
    }
    if url.path().ends_with(".json") {
        return Ok(url);
    }
    url.join("/.well-known/agent-card.json")
        .map_err(|err| A2aError::InvalidUrl(err.to_string()))
}

fn versions_match(actual: &str, supported: &str) -> bool {
    let actual = actual.trim();
    let supported = supported.trim();
    if actual == supported {
        return true;
    }
    let mut a = actual.split('.');
    let mut s = supported.split('.');
    match (a.next(), a.next(), s.next(), s.next()) {
        (Some(amaj), Some(amin), Some(smaj), Some(smin)) => amaj == smaj && amin == smin,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_card() -> Value {
        json!({
            "name": "Desktop Agent",
            "description": "Runs tasks on a workstation",
            "version": "1.0.0",
            "supportedInterfaces": [
                {"url": "http://127.0.0.1:8080/a2a", "protocolBinding": "JSONRPC", "protocolVersion": "1.0"},
                {"url": "http://127.0.0.1:8080/grpc", "protocolBinding": "GRPC", "protocolVersion": "1.0"}
            ],
            "capabilities": {"streaming": true},
            "skills": [
                {"id": "code_edit", "name": "Code edit", "description": "Edit files"},
                {"id": "shell", "name": "Shell", "description": "Run commands"}
            ]
        })
    }

    #[test]
    fn parses_and_validates_sample_card() {
        let card: AgentCard = serde_json::from_value(sample_card()).unwrap();
        card.validate().unwrap();
        let interface = card.jsonrpc_interface("1.0").unwrap();
        assert_eq!(interface.url, "http://127.0.0.1:8080/a2a");
        assert!(card.capabilities.streaming);
        assert_eq!(card.skills.len(), 2);
        assert!(card.skill("code_edit").is_some());
        assert!(card.skill("missing").is_none());
    }

    #[test]
    fn protocol_version_matching_uses_major_minor() {
        let card: AgentCard = serde_json::from_value(sample_card()).unwrap();
        assert!(card.jsonrpc_interface("1.0").is_ok());
        let mut card = card;
        card.supported_interfaces[0].protocol_version = "1.0.3".into();
        assert!(card.jsonrpc_interface("1.0").is_ok());
        card.supported_interfaces[0].protocol_version = "1.1".into();
        let err = card.jsonrpc_interface("1.0").unwrap_err();
        assert_eq!(err.category(), "version_unsupported");
    }

    #[test]
    fn rejects_missing_or_invalid_fields() {
        let mut value = sample_card();
        value["supportedInterfaces"] = json!([]);
        let card: AgentCard = serde_json::from_value(value).unwrap();
        assert_eq!(card.validate().unwrap_err().category(), "invalid_response");

        let mut value = sample_card();
        value["supportedInterfaces"][0]["url"] = json!("not-a-url");
        let card: AgentCard = serde_json::from_value(value).unwrap();
        assert!(card.validate().is_err());

        let mut value = sample_card();
        value["skills"] = json!([
            {"id": "dup", "name": "A", "description": ""},
            {"id": "dup", "name": "B", "description": ""}
        ]);
        let card: AgentCard = serde_json::from_value(value).unwrap();
        assert!(card.validate().is_err());
    }

    #[test]
    fn missing_jsonrpc_binding_is_reported_distinctly() {
        let mut card: AgentCard = serde_json::from_value(sample_card()).unwrap();
        card.supported_interfaces = vec![AgentInterface {
            url: "http://127.0.0.1/grpc".into(),
            protocol_binding: "GRPC".into(),
            tenant: None,
            protocol_version: "1.0".into(),
        }];
        assert_eq!(
            card.jsonrpc_interface("1.0").unwrap_err().category(),
            "unsupported"
        );
    }

    #[test]
    fn card_url_resolution_handles_base_and_explicit_paths() {
        assert_eq!(
            resolve_card_url("https://agent.example.com")
                .unwrap()
                .as_str(),
            "https://agent.example.com/.well-known/agent-card.json"
        );
        assert_eq!(
            resolve_card_url("https://agent.example.com/base")
                .unwrap()
                .as_str(),
            "https://agent.example.com/.well-known/agent-card.json"
        );
        assert_eq!(
            resolve_card_url("https://agent.example.com/custom/card.json")
                .unwrap()
                .as_str(),
            "https://agent.example.com/custom/card.json"
        );
        assert!(resolve_card_url("file:///tmp/card.json").is_err());
    }

    #[test]
    fn security_alias_is_accepted() {
        let mut value = sample_card();
        value["security"] = json!([{"bearer": []}]);
        let card: AgentCard = serde_json::from_value(value).unwrap();
        assert_eq!(card.security_requirements.len(), 1);
    }
}
