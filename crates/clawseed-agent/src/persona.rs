//! Persona resolution — derive a per-connection config/memory override from a
//! named entry in `config.agents`.
//!
//! A persona is a named bundle of overrides: soul (`identity` or
//! `system_prompt`), memory isolation (`memory_namespace`), and tool filters
//! (`allowed_tools`/`denied_tools`). Resolution clones the global `Config`,
//! applies the overrides, and optionally wraps the shared memory backend in a
//! [`NamespacedMemory`]. The resulting config + memory are then fed into the
//! existing `Agent::from_config_with_shared_components` path — the agent
//! assembly code is unchanged.
//!
//! See `docs/...` / `work_dirs/clawseed-persona-feature-plan.md` for the design.

use std::sync::Arc;

use clawseed_api::memory_traits::Memory;
use clawseed_config::schema::{AgentEntryConfig, AutonomyLevel, Config, IdentityConfig};
use clawseed_memory::namespaced::NamespacedMemory;

/// The output of persona resolution: a `Config` clone with persona overrides
/// applied, and an optional `NamespacedMemory` wrapping the shared backend.
///
/// Callers should use `config` in place of the global config and
/// `memory.unwrap_or(shared_memory)` in place of the shared memory.
pub struct PersonaOverrides {
    /// Cloned config with identity/system_prompt/tool overrides applied.
    pub config: Config,
    /// `Some(NamespacedMemory)` when `memory_namespace` was set; `None` when
    /// the persona shares the global memory space.
    pub memory: Option<Arc<dyn Memory>>,
}

/// Resolve a named persona into config + memory overrides.
///
/// - `name` is `None` or not present in `config.agents` → returns `None`
///   (caller uses the global config + shared memory as-is).
/// - The entry exists but `has_persona_overrides()` is false (only an
///   `api_key`) → returns `None` (no persona behaviour to apply).
/// - Otherwise → clones the config, applies soul/tool overrides, and wraps
///   memory in `NamespacedMemory` if `memory_namespace` is set.
///
/// Soul override is mutually exclusive:
/// - If `entry.identity` is set → it replaces `config.identity`, and any
///   `config.agent.system_prompt` is cleared (identity wins).
/// - Else if `entry.system_prompt` is set → it replaces
///   `config.agent.system_prompt`, and `config.identity` is reset to the
///   default (openclaw, no AIEOS) so the prompt builder's system_prompt branch
///   takes effect. This guarantees a persona's system_prompt is not shadowed
///   by a global AIEOS identity.
/// - Neither set → both are reset to the neutral built-in identity.
pub fn resolve_persona(
    config: &Config,
    name: Option<&str>,
    shared_memory: Arc<dyn Memory>,
) -> Option<PersonaOverrides> {
    let name = name?;
    let entry = config.agents.get(name)?;
    if !entry.has_persona_overrides() {
        return None;
    }

    let mut cfg = config.clone();
    apply_soul_override(&mut cfg, entry);
    apply_tool_overrides(&mut cfg, entry);
    apply_skill_overrides(&mut cfg, entry);
    apply_provider_overrides(&mut cfg, entry);
    cfg.autonomy.level = entry.permission_mode.unwrap_or(AutonomyLevel::ReadOnly);
    if let Some(max) = entry.max_tool_iterations {
        cfg.agent.max_tool_iterations = max;
    }
    cfg.agent.memory_namespace = entry.memory_namespace.clone();

    let memory = entry
        .memory_namespace
        .as_ref()
        .map(|ns| Arc::new(NamespacedMemory::new(shared_memory, ns.clone())) as Arc<dyn Memory>);

    Some(PersonaOverrides {
        config: cfg,
        memory,
    })
}

/// Apply the mutually-exclusive persona soul (identity XOR system_prompt).
fn apply_soul_override(cfg: &mut Config, entry: &AgentEntryConfig) {
    if let Some(identity) = entry.identity.as_ref() {
        cfg.identity = identity.clone();
        // Identity wins over system_prompt — clear any prompt override so the
        // two don't compete in the prompt builder's priority table.
        cfg.agent.system_prompt = None;
    } else if let Some(system_prompt) = entry.system_prompt.as_ref() {
        cfg.agent.system_prompt = Some(system_prompt.clone());
        // Reset identity to default so a global AIEOS identity doesn't shadow
        // the persona's system_prompt (AIEOS has higher priority in the
        // prompt builder). With a default openclaw identity and no
        // personality_dir, the builder falls through to the system_prompt.
        cfg.identity = IdentityConfig::default();
    } else {
        // A persona with no custom soul uses the built-in neutral identity;
        // it does not inherit a separately configured global soul.
        cfg.agent.system_prompt = None;
        cfg.identity = IdentityConfig::default();
    }
}

/// Effective permission mode for a named persona. Unconfigured personas use
/// the safe default ([AutonomyLevel::ReadOnly]).
pub fn permission_mode(config: &Config, name: Option<&str>) -> AutonomyLevel {
    name.and_then(|name| config.agents.get(name))
        .and_then(|entry| entry.permission_mode)
        .unwrap_or(AutonomyLevel::ReadOnly)
}

/// Apply the persona's tool selection.
///
/// A non-empty list replaces the global allow list. An empty list is a legacy
/// entry written before persona-only admission, when empty meant "inherit the
/// global list"; keep that behavior so upgrading does not silently remove
/// every tool. An explicit "no tools" selection stores [PERSONA_NO_TOOLS],
/// which matches no tool name.
fn apply_tool_overrides(cfg: &mut Config, entry: &AgentEntryConfig) {
    if entry.allowed_tools.is_empty() {
        if !entry.denied_tools.is_empty() {
            cfg.agent.denied_tools = entry.denied_tools.clone();
        }
    } else {
        cfg.agent.allowed_tools = entry.allowed_tools.clone();
        cfg.agent.denied_tools = entry.denied_tools.clone();
    }
}

/// Apply the persona's complete skill selection.
fn apply_skill_overrides(cfg: &mut Config, entry: &AgentEntryConfig) {
    cfg.skills.excluded = entry.denied_skills.clone();
}

/// Apply model/thinking overrides to the active provider profile.
fn apply_provider_overrides(cfg: &mut Config, entry: &AgentEntryConfig) {
    let requested_provider = entry
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    if let Some(provider) = entry.provider.as_ref().filter(|p| !p.trim().is_empty())
        && cfg.providers.models.contains_key(provider.trim())
    {
        cfg.providers.fallback = Some(provider.trim().to_string());
    }
    let Some(fallback) = cfg.providers.fallback.clone() else {
        return;
    };
    let selected_default_model = cfg
        .providers
        .models
        .get(&fallback)
        .and_then(|p| p.model.clone());
    let stale_cross_provider_model = entry
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .is_some_and(|model| {
            requested_provider.is_some_and(|_selected| {
                selected_default_model.as_deref() != Some(model)
                    && cfg.providers.models.values().any(|p| {
                        p.model.as_deref() == Some(model)
                            && p.model.as_deref() != selected_default_model.as_deref()
                    })
            })
        });
    let Some(provider) = cfg.providers.models.get_mut(&fallback) else {
        return;
    };

    if let Some(model) = entry.model.as_ref().filter(|m| !m.trim().is_empty()) {
        // A persona saved before provider routing was added can retain the
        // previous provider's model. If that model is exactly another saved
        // profile's default, prefer the selected provider's default so a
        // DeepSeek persona cannot accidentally call Mimo with a Mimo model.
        if stale_cross_provider_model {
            if let Some(selected_model) = selected_default_model.clone() {
                provider.model = Some(selected_model);
            }
        } else {
            if provider.model.as_deref() != Some(model.trim()) {
                provider.vision = Default::default();
            }
            provider.model = Some(model.trim().to_string());
        }
    }

    if let Some(vision) = entry.vision {
        provider.vision = vision;
    }

    if let Some(enabled) = entry.thinking_enabled {
        if entry.reasoning_effort.is_none() {
            provider.reasoning_effort = Some(if enabled { "medium" } else { "none" }.into());
        }
        let thinking_type = if enabled { "enabled" } else { "disabled" };
        let mut extra = provider
            .provider_extra
            .take()
            .unwrap_or_else(|| serde_json::json!({}));
        if !extra.is_object() {
            extra = serde_json::json!({});
        }
        if let Some(obj) = extra.as_object_mut() {
            obj.insert(
                "thinking".to_string(),
                serde_json::json!({ "type": thinking_type }),
            );
        }
        provider.provider_extra = Some(extra);
    }

    if let Some(effort) = entry
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        provider.reasoning_effort = Some(effort.to_ascii_lowercase());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity;
    use clawseed_config::schema::{
        AgentConfig, AgentEntryConfig, IdentityConfig, ModelProviderConfig,
    };
    use clawseed_memory::none::NoneMemory;

    fn base_config() -> Config {
        Config {
            identity: IdentityConfig {
                format: "aieos".into(),
                aieos_inline: Some(r#"{"identity":{"names":{"first":"GlobalAieos"}}}"#.into()),
                aieos_path: None,
                personality_dir: None,
            },
            agent: AgentConfig {
                allowed_tools: vec!["global_*".into()],
                denied_tools: vec![],
                system_prompt: None,
                ..Default::default()
            },
            // Give the global memory namespace a marker so we can verify it's
            // left untouched by persona resolution.
            memory: clawseed_config::schema::MemoryConfig {
                namespace: Some("global_ns".into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn none_mem() -> Arc<dyn Memory> {
        Arc::new(NoneMemory::new())
    }

    #[test]
    fn persona_vision_inherits_only_for_the_same_model() {
        use clawseed_config::schema::VisionMode;
        let mut config = base_config();
        config.providers.fallback = Some("test".into());
        config.providers.models.insert(
            "test".into(),
            serde_json::from_value(serde_json::json!({
                "model": "vision-model", "vision": "enabled"
            }))
            .unwrap(),
        );
        for (model, vision, expected) in [
            (None, None, VisionMode::Enabled),
            (Some("vision-model"), None, VisionMode::Enabled),
            (Some("text-model"), None, VisionMode::Auto),
            (
                Some("text-model"),
                Some(VisionMode::Disabled),
                VisionMode::Disabled,
            ),
            (
                Some("other-vision"),
                Some(VisionMode::Enabled),
                VisionMode::Enabled,
            ),
            (None, Some(VisionMode::Auto), VisionMode::Auto),
        ] {
            let mut resolved = config.clone();
            apply_provider_overrides(
                &mut resolved,
                &AgentEntryConfig {
                    model: model.map(String::from),
                    vision,
                    ..Default::default()
                },
            );
            assert_eq!(
                resolved.providers.fallback_provider().unwrap().vision,
                expected
            );
        }
        assert_eq!(
            config.providers.fallback_provider().unwrap().vision,
            VisionMode::Enabled
        );
    }

    #[test]
    fn persona_max_tool_iterations_overrides_global_and_inherits_when_unset() {
        let mut config = base_config();
        config.agent.max_tool_iterations = 10;
        config.agents.insert(
            "worker".into(),
            AgentEntryConfig {
                max_tool_iterations: Some(40),
                ..Default::default()
            },
        );
        config.agents.insert(
            "plain".into(),
            AgentEntryConfig {
                system_prompt: Some("hello".into()),
                ..Default::default()
            },
        );

        let worker =
            resolve_persona(&config, Some("worker"), none_mem()).expect("worker overrides");
        assert_eq!(worker.config.agent.max_tool_iterations, 40);
        let plain = resolve_persona(&config, Some("plain"), none_mem()).expect("plain overrides");
        assert_eq!(plain.config.agent.max_tool_iterations, 10);
        assert_eq!(config.agent.max_tool_iterations, 10);
    }

    #[test]
    fn none_name_returns_none() {
        let cfg = base_config();
        assert!(resolve_persona(&cfg, None, none_mem()).is_none());
    }

    #[test]
    fn unknown_name_returns_none() {
        let cfg = base_config();
        assert!(resolve_persona(&cfg, Some("missing"), none_mem()).is_none());
    }

    #[test]
    fn api_key_only_entry_returns_none() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "keyonly".into(),
            AgentEntryConfig {
                api_key: Some("sk-x".into()),
                ..Default::default()
            },
        );
        assert!(resolve_persona(&cfg, Some("keyonly"), none_mem()).is_none());
    }

    #[test]
    fn identity_override_replaces_global_identity_and_clears_system_prompt() {
        let mut cfg = base_config();
        cfg.agent.system_prompt = Some("global prompt".into());
        cfg.agents.insert(
            "nova".into(),
            AgentEntryConfig {
                identity: Some(IdentityConfig {
                    format: "aieos".into(),
                    aieos_inline: Some(r#"{"identity":{"names":{"first":"Nova"}}}"#.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("nova"), none_mem()).expect("persona resolved");
        assert_eq!(
            ov.config.identity.aieos_inline.as_deref(),
            Some(r#"{"identity":{"names":{"first":"Nova"}}}"#)
        );
        assert_eq!(ov.config.identity.format, "aieos");
        assert!(
            ov.config.agent.system_prompt.is_none(),
            "system_prompt must be cleared when identity is set"
        );
        assert!(
            ov.memory.is_none(),
            "no memory_namespace → no NamespacedMemory"
        );
        // Global config untouched.
        assert_eq!(
            cfg.identity.aieos_inline.as_deref(),
            Some(r#"{"identity":{"names":{"first":"GlobalAieos"}}}"#)
        );
    }

    #[test]
    fn system_prompt_override_resets_global_aieos_identity() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "analyst".into(),
            AgentEntryConfig {
                system_prompt: Some("You are a terse analyst.".into()),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("analyst"), none_mem()).expect("persona resolved");
        assert_eq!(
            ov.config.agent.system_prompt.as_deref(),
            Some("You are a terse analyst.")
        );
        // Identity must be reset to default (openclaw, no AIEOS) so the
        // system_prompt branch in the prompt builder actually fires.
        assert!(!identity::is_aieos_configured(&ov.config.identity));
        assert_eq!(ov.config.identity.format, "openclaw");
        assert!(ov.config.identity.aieos_inline.is_none());
        assert!(ov.config.identity.aieos_path.is_none());
        assert!(ov.config.identity.personality_dir.is_none());
    }

    #[test]
    fn memory_namespace_wraps_shared_memory() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "iso".into(),
            AgentEntryConfig {
                memory_namespace: Some("persona_iso".into()),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("iso"), none_mem()).expect("persona resolved");
        let mem = ov.memory.expect("NamespacedMemory should be present");
        assert_eq!(mem.name(), "none"); // wraps NoneMemory; name delegates to inner
    }

    #[test]
    fn tool_overrides_replace_global_filters() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "locked".into(),
            AgentEntryConfig {
                allowed_tools: vec!["file_*".into(), "memory_*".into()],
                denied_tools: vec!["shell".into()],
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("locked"), none_mem()).expect("persona resolved");
        assert_eq!(ov.config.agent.allowed_tools, vec!["file_*", "memory_*"]);
        assert_eq!(ov.config.agent.denied_tools, vec!["shell"]);
        // Global untouched.
        assert_eq!(cfg.agent.allowed_tools, vec!["global_*"]);
    }

    #[test]
    fn skill_selection_replaces_global_exclusions() {
        let mut cfg = base_config();
        cfg.skills.excluded = vec!["global-skill".into()];
        cfg.agents.insert(
            "focused".into(),
            AgentEntryConfig {
                denied_skills: vec!["persona-skill".into(), "global-skill".into()],
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("focused"), none_mem()).expect("persona resolved");
        assert_eq!(
            ov.config.skills.excluded,
            vec!["persona-skill".to_string(), "global-skill".to_string()]
        );
        assert_eq!(cfg.skills.excluded, vec!["global-skill"]);
    }

    #[test]
    fn provider_overrides_apply_model_and_thinking_to_fallback_profile() {
        let mut cfg = base_config();
        cfg.providers.fallback = Some("default".into());
        cfg.providers.models.insert(
            "default".into(),
            ModelProviderConfig {
                vision: Default::default(),
                api_key: None,
                name: None,
                base_url: None,
                api_path: None,
                model: Some("global-model".into()),
                models: vec!["global-model".into(), "persona-model".into()],
                temperature: None,
                timeout_secs: None,
                extra_headers: std::collections::HashMap::new(),
                wire_api: None,
                max_tokens: None,
                context_window_tokens: None,
                model_context_windows: std::collections::HashMap::new(),
                reasoning_effort: None,
                reasoning_levels: None,
                provider_extra: Some(serde_json::json!({
                    "thinking": { "type": "enabled" },
                    "other": "kept"
                })),
                merge_system_into_user: false,
            },
        );
        cfg.agents.insert(
            "fast".into(),
            AgentEntryConfig {
                model: Some("persona-model".into()),
                thinking_enabled: Some(false),
                reasoning_effort: Some("high".into()),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("fast"), none_mem()).expect("persona resolved");
        let provider = ov
            .config
            .providers
            .models
            .get("default")
            .expect("provider profile");
        assert_eq!(provider.model.as_deref(), Some("persona-model"));
        assert_eq!(provider.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            provider.provider_extra.as_ref().and_then(|extra| {
                extra
                    .get("thinking")
                    .and_then(|thinking| thinking.get("type"))
                    .and_then(|value| value.as_str())
            }),
            Some("disabled")
        );
        assert_eq!(
            provider
                .provider_extra
                .as_ref()
                .and_then(|extra| extra.get("other"))
                .and_then(|value| value.as_str()),
            Some("kept")
        );

        let global_provider = cfg.providers.models.get("default").expect("global profile");
        assert_eq!(global_provider.model.as_deref(), Some("global-model"));
        assert_eq!(
            global_provider.provider_extra.as_ref().and_then(|extra| {
                extra
                    .get("thinking")
                    .and_then(|thinking| thinking.get("type"))
                    .and_then(|value| value.as_str())
            }),
            Some("enabled")
        );
    }

    #[test]
    fn omitted_soul_resolves_to_neutral_defaults_and_legacy_tools_inherit_global() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "memonly".into(),
            AgentEntryConfig {
                memory_namespace: Some("persona_memonly".into()),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("memonly"), none_mem()).expect("persona resolved");
        assert!(!identity::is_aieos_configured(&ov.config.identity));
        // A legacy empty list predates persona-only admission and must keep
        // inheriting the global allow list instead of disabling every tool.
        assert_eq!(ov.config.agent.allowed_tools, vec!["global_*"]);
        assert_eq!(
            ov.config.agent.memory_namespace.as_deref(),
            Some("persona_memonly")
        );
        assert!(ov.memory.is_some());
    }

    #[test]
    fn explicit_no_tools_sentinel_disables_every_tool() {
        let mut cfg = base_config();
        cfg.agents.insert(
            "off".into(),
            AgentEntryConfig {
                allowed_tools: vec![clawseed_config::schema::PERSONA_NO_TOOLS.into()],
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("off"), none_mem()).expect("persona resolved");
        assert_eq!(
            ov.config.agent.allowed_tools,
            vec![clawseed_config::schema::PERSONA_NO_TOOLS]
        );
    }

    #[test]
    fn provider_and_memory_config_left_untouched() {
        let mut cfg = base_config();
        // base_config sets memory.namespace = "global_ns" as a marker.
        cfg.agents.insert(
            "nova".into(),
            AgentEntryConfig {
                identity: Some(IdentityConfig::default()),
                memory_namespace: Some("persona_nova".into()),
                ..Default::default()
            },
        );

        let ov = resolve_persona(&cfg, Some("nova"), none_mem()).expect("persona resolved");
        // cfg.memory.namespace (the column namespace) is NOT changed by persona.
        assert_eq!(ov.config.memory.namespace.as_deref(), Some("global_ns"));
        assert_eq!(
            ov.config.agent.memory_namespace.as_deref(),
            Some("persona_nova")
        );
    }
    #[test]
    fn permission_mode_defaults_to_readonly_and_entry_overrides_it() {
        let mut config = base_config();
        assert_eq!(
            permission_mode(&config, Some("missing")),
            AutonomyLevel::ReadOnly
        );
        config.agents.insert(
            "reviewer".into(),
            AgentEntryConfig {
                model: Some("review-model".into()),
                permission_mode: Some(AutonomyLevel::Supervised),
                ..Default::default()
            },
        );
        assert_eq!(
            permission_mode(&config, Some("reviewer")),
            AutonomyLevel::Supervised
        );
        let resolved =
            resolve_persona(&config, Some("reviewer"), Arc::new(NoneMemory::new())).unwrap();
        assert_eq!(resolved.config.autonomy.level, AutonomyLevel::Supervised);

        config.agents.insert(
            "legacy".into(),
            AgentEntryConfig {
                model: Some("legacy-model".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            permission_mode(&config, Some("legacy")),
            AutonomyLevel::ReadOnly
        );
        let resolved =
            resolve_persona(&config, Some("legacy"), Arc::new(NoneMemory::new())).unwrap();
        assert_eq!(resolved.config.autonomy.level, AutonomyLevel::ReadOnly);
    }
}
