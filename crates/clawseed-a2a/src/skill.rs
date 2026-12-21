//! Remote skill allowlisting and lazy tool naming helpers.

use clawseed_config::schema::A2aAgentConfig;

use crate::card::{AgentCard, AgentSkill};
use crate::error::A2aError;

/// True when the configured allowlist permits calling `skill_id`.
/// An empty allowlist denies every skill; `*` allows all declared skills.
pub fn is_skill_allowed(agent: &A2aAgentConfig, skill_id: &str) -> bool {
    agent
        .allowed_skills
        .iter()
        .any(|allowed| allowed == "*" || allowed == skill_id)
}

/// Validate that a skill is allowlisted and declared by the Agent Card.
pub fn resolve_allowed_skill<'a>(
    agent: &A2aAgentConfig,
    card: &'a AgentCard,
    skill_id: &str,
) -> Result<&'a AgentSkill, A2aError> {
    if !is_skill_allowed(agent, skill_id) {
        return Err(A2aError::PolicyDenied(format!(
            "skill {skill_id} is not in allowed_skills for agent {}",
            agent.id
        )));
    }
    card.skill(skill_id).ok_or_else(|| {
        A2aError::InvalidArguments(format!(
            "skill {skill_id} is not declared by agent {}",
            agent.id
        ))
    })
}

/// Deterministic, LLM-safe tool name for a remote agent skill. Used when a
/// future lazy registration layer explicitly exposes individual skill tools;
/// the default M1 surface keeps a fixed set of tools for prompt-cache
/// stability.
pub fn skill_tool_name(agent_id: &str, skill_id: &str) -> String {
    fn sanitize(value: &str) -> String {
        let mut out = String::new();
        for ch in value.chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
            } else if !out.ends_with('_') {
                out.push('_');
            }
        }
        out.trim_matches('_').chars().take(48).collect()
    }
    format!("a2a__{}__{}", sanitize(agent_id), sanitize(skill_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{AgentCapabilities, AgentInterface};

    fn card() -> AgentCard {
        AgentCard {
            name: "Desktop".into(),
            description: "Test".into(),
            supported_interfaces: vec![AgentInterface {
                url: "https://agent.example/a2a".into(),
                protocol_binding: "JSONRPC".into(),
                tenant: None,
                protocol_version: "1.0".into(),
            }],
            provider: None,
            version: "1.0.0".into(),
            documentation_url: None,
            capabilities: AgentCapabilities::default(),
            security_schemes: Default::default(),
            security_requirements: Vec::new(),
            default_input_modes: Vec::new(),
            default_output_modes: Vec::new(),
            skills: vec![
                AgentSkill {
                    id: "code_edit".into(),
                    name: "Edit".into(),
                    description: "Edit files".into(),
                    ..AgentSkill::default()
                },
                AgentSkill {
                    id: "shell".into(),
                    name: "Shell".into(),
                    description: "Run commands".into(),
                    ..AgentSkill::default()
                },
            ],
            signatures: Vec::new(),
            icon_url: None,
        }
    }

    fn agent(allowed: Vec<&str>) -> A2aAgentConfig {
        A2aAgentConfig {
            id: "desktop-1".into(),
            name: "Desktop".into(),
            agent_card_url: "https://agent.example".into(),
            allowed_skills: allowed.into_iter().map(str::to_string).collect(),
            ..A2aAgentConfig::default()
        }
    }

    #[test]
    fn empty_allowlist_denies_and_wildcard_allows() {
        let config = agent(vec![]);
        assert!(!is_skill_allowed(&config, "shell"));
        let config = agent(vec!["*"]);
        assert!(is_skill_allowed(&config, "shell"));
        let config = agent(vec!["code_edit"]);
        assert!(is_skill_allowed(&config, "code_edit"));
        assert!(!is_skill_allowed(&config, "shell"));
    }

    #[test]
    fn resolve_rejects_disallowed_or_unknown_skill() {
        let card = card();
        let config = agent(vec!["code_edit"]);
        assert!(resolve_allowed_skill(&config, &card, "code_edit").is_ok());
        assert_eq!(
            resolve_allowed_skill(&config, &card, "shell")
                .unwrap_err()
                .category(),
            "policy_denied"
        );
        let config = agent(vec!["*"]);
        assert_eq!(
            resolve_allowed_skill(&config, &card, "missing")
                .unwrap_err()
                .category(),
            "invalid_arguments"
        );
    }

    #[test]
    fn skill_tool_name_is_deterministic_and_sanitized() {
        assert_eq!(
            skill_tool_name("Desktop-1", "Code Edit/v2"),
            "a2a__desktop_1__code_edit_v2"
        );
        assert_eq!(skill_tool_name("a", "b"), skill_tool_name("a", "b"));
    }
}
