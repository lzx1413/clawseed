//! Compatibility mapping for consolidated built-in tool names.
//!
//! Several built-ins were merged into single action-based tools (`memory`,
//! `plugin`). Legacy names still appear in model output, saved configs, and
//! approval allowlists, so callers resolve them through this module instead of
//! hardcoding the mapping.

use serde_json::Value;

/// Map a legacy tool name to `(canonical tool name, action)`.
pub fn legacy_call_target(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "memory_store" => Some(("memory", "store")),
        "memory_update" => Some(("memory", "update")),
        "memory_forget" => Some(("memory", "forget")),
        "memory_purge" => Some(("memory", "purge")),
        "memory_export" => Some(("memory", "export")),
        "plugin_list" => Some(("plugin", "list")),
        "plugin_create" => Some(("plugin", "create")),
        "plugin_validate" => Some(("plugin", "validate")),
        _ => None,
    }
}

/// Canonical tool name for a legacy alias, or the input unchanged.
pub fn canonical_tool_name(name: &str) -> &str {
    legacy_call_target(name)
        .map(|(canonical, _)| canonical)
        .unwrap_or(name)
}

/// Map an exact legacy tool filter pattern to its canonical tool name.
///
/// Wildcards and unrelated names pass through unchanged.
pub fn canonicalize_filter_pattern(pattern: &str) -> String {
    canonical_tool_name(pattern).to_string()
}

/// Expand a legacy wildcard filter pattern to the canonical tool names it now
/// covers. Exact legacy names are handled separately because they carry action
/// semantics.
pub fn expand_filter_pattern(pattern: &str) -> Vec<String> {
    match pattern {
        "memory_*" => vec!["memory".to_string(), "memory_recall".to_string()],
        "plugin_*" => vec!["plugin".to_string()],
        _ => vec![canonicalize_filter_pattern(pattern)],
    }
}

/// The legacy name corresponding to a canonical action call, if any.
///
/// Used so existing approval allowlists/denylists written against the old
/// per-action tool names keep matching the merged tool without broadening them
/// to unrelated actions.
pub fn legacy_name_for_call(name: &str, arguments: &Value) -> Option<&'static str> {
    let action = arguments.get("action").and_then(Value::as_str)?;
    match (name, action) {
        ("memory", "store") => Some("memory_store"),
        ("memory", "update") => Some("memory_update"),
        ("memory", "forget") => Some("memory_forget"),
        ("memory", "purge") => Some("memory_purge"),
        ("memory", "export") => Some("memory_export"),
        ("plugin", "list") => Some("plugin_list"),
        ("plugin", "create") => Some("plugin_create"),
        ("plugin", "validate") => Some("plugin_validate"),
        _ => None,
    }
}

/// Rewrite a legacy tool call name/arguments to the canonical action form.
pub fn normalize_tool_call(name: &mut String, arguments: &mut Value) {
    let Some((canonical, action)) = legacy_call_target(name) else {
        return;
    };
    *name = canonical.to_string();
    if let Value::Object(map) = arguments {
        map.entry("action".to_string())
            .or_insert_with(|| Value::String(action.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_legacy_memory_call() {
        let mut name = "memory_store".to_string();
        let mut args = json!({"key": "k", "content": "v"});
        normalize_tool_call(&mut name, &mut args);
        assert_eq!(name, "memory");
        assert_eq!(args["action"], "store");
    }

    #[test]
    fn legacy_name_for_call_matches_action() {
        assert_eq!(
            legacy_name_for_call("memory", &json!({"action": "update"})),
            Some("memory_update")
        );
        assert_eq!(
            legacy_name_for_call("memory", &json!({"action": "recall"})),
            None
        );
    }

    #[test]
    fn filter_patterns_map_exact_names_only() {
        assert_eq!(canonicalize_filter_pattern("plugin_create"), "plugin");
        assert_eq!(canonicalize_filter_pattern("plugin_*"), "plugin_*");
        assert_eq!(canonicalize_filter_pattern("*"), "*");
        assert_eq!(
            expand_filter_pattern("memory_*"),
            vec!["memory".to_string(), "memory_recall".to_string()]
        );
        assert_eq!(
            expand_filter_pattern("plugin_*"),
            vec!["plugin".to_string()]
        );
    }
}
