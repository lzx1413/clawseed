//! Default implementation of the ToolRegistry trait.
//!
//! Uses DashMap for lock-free concurrent access, safe in async contexts.
//! Caches ToolSpecs and invalidates on mutation.

use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;

use clawseed_api::tool::{Tool, ToolSpec};
use clawseed_api::tool_registry::{ToolEntry, ToolRegistry, ToolSource};

/// Default ToolRegistry implementation using DashMap for concurrent access.
pub struct DefaultToolRegistry {
    tools: DashMap<String, (Arc<dyn Tool>, ToolEntry)>,
    cached_specs: RwLock<Option<Vec<ToolSpec>>>,
    allowed_patterns: std::sync::RwLock<Vec<String>>,
    denied_patterns: std::sync::RwLock<Vec<String>>,
    /// Canonical tools whose allowlist came only from legacy per-action names.
    action_restricted_allowed: std::sync::RwLock<std::collections::HashSet<String>>,
    /// Canonical tool -> legacy action names allowed by `allowed_tools`.
    legacy_allowed_actions:
        std::sync::RwLock<std::collections::HashMap<String, std::collections::HashSet<String>>>,
    /// Canonical tool -> legacy action names denied by `denied_tools`.
    legacy_denied_actions:
        std::sync::RwLock<std::collections::HashMap<String, std::collections::HashSet<String>>>,
    mcp_tool_filters: std::sync::RwLock<std::collections::HashMap<String, Vec<String>>>,
    deferred_mcp: parking_lot::RwLock<Option<Arc<crate::mcp::ActivatedToolSet>>>,
}

impl Default for DefaultToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: DashMap::new(),
            cached_specs: RwLock::new(None),
            allowed_patterns: std::sync::RwLock::new(Vec::new()),
            denied_patterns: std::sync::RwLock::new(Vec::new()),
            action_restricted_allowed: std::sync::RwLock::new(std::collections::HashSet::new()),
            legacy_allowed_actions: std::sync::RwLock::new(std::collections::HashMap::new()),
            legacy_denied_actions: std::sync::RwLock::new(std::collections::HashMap::new()),
            mcp_tool_filters: std::sync::RwLock::new(std::collections::HashMap::new()),
            deferred_mcp: parking_lot::RwLock::new(None),
        }
    }

    /// Create a registry with filtering configuration.
    pub fn with_filters(
        allowed_tools: Vec<String>,
        denied_tools: Vec<String>,
        mcp_tool_filters: std::collections::HashMap<String, Vec<String>>,
    ) -> Self {
        let registry = Self {
            tools: DashMap::new(),
            cached_specs: RwLock::new(None),
            allowed_patterns: std::sync::RwLock::new(Vec::new()),
            denied_patterns: std::sync::RwLock::new(Vec::new()),
            action_restricted_allowed: std::sync::RwLock::new(std::collections::HashSet::new()),
            legacy_allowed_actions: std::sync::RwLock::new(std::collections::HashMap::new()),
            legacy_denied_actions: std::sync::RwLock::new(std::collections::HashMap::new()),
            mcp_tool_filters: std::sync::RwLock::new(mcp_tool_filters),
            deferred_mcp: parking_lot::RwLock::new(None),
        };
        registry.apply_filters(allowed_tools, denied_tools);
        registry
    }

    fn apply_filters(&self, allowed_tools: Vec<String>, denied_tools: Vec<String>) {
        use std::collections::{HashMap, HashSet};

        let mut allowed_patterns = Vec::new();
        let mut unrestricted_allowed = Vec::new();
        let mut legacy_allowed: HashMap<String, HashSet<String>> = HashMap::new();
        for raw in allowed_tools {
            if let Some((canonical, action)) = crate::tool_compat::legacy_call_target(&raw) {
                legacy_allowed
                    .entry(canonical.to_string())
                    .or_default()
                    .insert(action.to_string());
                allowed_patterns.push(canonical.to_string());
            } else {
                for expanded in crate::tool_compat::expand_filter_pattern(&raw) {
                    unrestricted_allowed.push(expanded.clone());
                    allowed_patterns.push(expanded);
                }
            }
        }
        let restricted: HashSet<String> = legacy_allowed
            .keys()
            .filter(|canonical| {
                !unrestricted_allowed
                    .iter()
                    .any(|pattern| glob_match(canonical, pattern))
            })
            .cloned()
            .collect();

        let mut denied_patterns = Vec::new();
        let mut legacy_denied: HashMap<String, HashSet<String>> = HashMap::new();
        for raw in denied_tools {
            if let Some((canonical, action)) = crate::tool_compat::legacy_call_target(&raw) {
                legacy_denied
                    .entry(canonical.to_string())
                    .or_default()
                    .insert(action.to_string());
            } else {
                denied_patterns.extend(crate::tool_compat::expand_filter_pattern(&raw));
            }
        }

        *self.allowed_patterns.write().unwrap() = allowed_patterns;
        *self.denied_patterns.write().unwrap() = denied_patterns;
        *self.action_restricted_allowed.write().unwrap() = restricted;
        *self.legacy_allowed_actions.write().unwrap() = legacy_allowed;
        *self.legacy_denied_actions.write().unwrap() = legacy_denied;
        *self.cached_specs.write() = None;
    }

    /// Update filter patterns at runtime (e.g. on config change).
    /// Invalidates cached specs so the next query reflects the new filters.
    pub fn update_filters(&self, allowed_tools: Vec<String>, denied_tools: Vec<String>) {
        self.apply_filters(allowed_tools, denied_tools);
    }

    /// Update per-MCP-server tool filters at runtime.
    pub fn update_mcp_filters(&self, filters: std::collections::HashMap<String, Vec<String>>) {
        *self.mcp_tool_filters.write().unwrap() = filters;
        *self.cached_specs.write() = None;
    }

    /// Hide all MCP tools until `gate` activates them by name.
    pub fn set_deferred_mcp_gate(&self, gate: Arc<crate::mcp::ActivatedToolSet>) {
        *self.deferred_mcp.write() = Some(gate);
        *self.cached_specs.write() = None;
    }

    /// Check if a tool name is allowed based on config patterns.
    fn is_tool_allowed(&self, name: &str, source: &ToolSource) -> bool {
        let allowed = self.allowed_patterns.read().unwrap();
        let denied = self.denied_patterns.read().unwrap();
        // Denied takes precedence
        if denied.iter().any(|p| glob_match(name, p)) {
            return false;
        }
        if let ToolSource::Mcp { server } = source {
            if let Some(gate) = self.deferred_mcp.read().clone()
                && !gate.is_activated(name)
            {
                return false;
            }
            // Per-MCP-server filters apply to both the fully-qualified tool name
            // and the server-local tool name (`mcp__<server>__<tool>`).
            // Patterns may be negated with a leading `!` to exclude a tool
            // while the rest remain allowed.
            let filters = self.mcp_tool_filters.read().unwrap();
            if let Some(filters) = filters.get(server) {
                let prefix = format!("mcp__{server}__");
                let short_name = name.strip_prefix(&prefix).unwrap_or(name);
                let matches =
                    |pattern: &str| glob_match(name, pattern) || glob_match(short_name, pattern);
                let has_positive = filters.iter().any(|pattern| !pattern.starts_with('!'));
                let allowed_by_positive = !has_positive
                    || filters
                        .iter()
                        .filter(|pattern| !pattern.starts_with('!'))
                        .any(|pattern| matches(pattern));
                let denied_by_negative = filters
                    .iter()
                    .any(|pattern| pattern.strip_prefix('!').is_some_and(&matches));
                if !allowed_by_positive || denied_by_negative {
                    return false;
                }
            }
        }
        // If allowed_patterns is empty, allow all
        if allowed.is_empty() {
            return true;
        }
        // Check allowed patterns
        allowed.iter().any(|p| glob_match(name, p))
    }

    /// Register a tool, replacing any existing tool with the same name.
    /// Returns the previous entry if one was replaced.
    pub fn register_or_replace(
        &self,
        tool: Box<dyn Tool>,
        source: ToolSource,
    ) -> Option<ToolEntry> {
        let name = tool.name().to_string();
        let arc: Arc<dyn Tool> = Arc::from(tool);
        let entry = ToolEntry { source };

        let old = self.tools.insert(name, (arc, entry.clone()));

        // Invalidate cached specs
        *self.cached_specs.write() = None;

        old.map(|(_, e)| e)
    }

    /// Bulk-register tools from a Vec, all with the same source.
    /// Returns the number of tools successfully registered.
    pub fn register_all(&self, tools: Vec<Box<dyn Tool>>, source: ToolSource) -> usize {
        let mut count = 0;
        for tool in tools {
            let name = tool.name().to_string();
            use dashmap::mapref::entry::Entry;
            match self.tools.entry(name) {
                Entry::Occupied(_) => continue,
                Entry::Vacant(entry) => {
                    let arc: Arc<dyn Tool> = Arc::from(tool);
                    let entry_meta = ToolEntry {
                        source: source.clone(),
                    };
                    entry.insert((arc, entry_meta));
                    count += 1;
                }
            }
        }
        if count > 0 {
            *self.cached_specs.write() = None;
        }
        count
    }

    /// Register a pre-Arced tool. Returns false if a tool with the same name already exists.
    pub fn register_arc(&self, tool: Arc<dyn Tool>, source: ToolSource) -> bool {
        let name = tool.name().to_string();
        use dashmap::mapref::entry::Entry;
        match self.tools.entry(name) {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                let entry_meta = ToolEntry { source };
                entry.insert((tool, entry_meta));
                *self.cached_specs.write() = None;
                true
            }
        }
    }

    /// Bulk-register pre-Arced tools, all with the same source.
    /// Returns the number of tools successfully registered.
    pub fn register_all_arc(&self, tools: Vec<Arc<dyn Tool>>, source: ToolSource) -> usize {
        let mut count = 0;
        for tool in tools {
            let name = tool.name().to_string();
            use dashmap::mapref::entry::Entry;
            match self.tools.entry(name) {
                Entry::Occupied(_) => continue,
                Entry::Vacant(entry) => {
                    let entry_meta = ToolEntry {
                        source: source.clone(),
                    };
                    entry.insert((tool, entry_meta));
                    count += 1;
                }
            }
        }
        if count > 0 {
            *self.cached_specs.write() = None;
        }
        count
    }

    /// Remove all tools matching a given source.
    /// Returns the number of tools removed.
    pub fn unregister_by_source(&self, source: &ToolSource) -> usize {
        let keys_to_remove: Vec<String> = self
            .tools
            .iter()
            .filter(|entry| &entry.value().1.source == source)
            .map(|entry| entry.key().clone())
            .collect();

        let count = keys_to_remove.len();
        for key in keys_to_remove {
            self.tools.remove(&key);
        }
        if count > 0 {
            *self.cached_specs.write() = None;
        }
        count
    }

    fn rebuild_specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<_> = self
            .tools
            .iter()
            .filter(|entry| self.is_tool_allowed(entry.key(), &entry.value().1.source))
            .map(|entry| entry.value().0.spec())
            .collect();
        // DashMap iteration order differs between connections. Both the system
        // prompt and native tools payload must share a deterministic ordering.
        specs.sort_by(|left, right| left.name.cmp(&right.name));
        specs
    }
}

/// Check if a tool name matches a glob pattern.
/// Supports `*` (any sequence) and `?` (single char).
fn glob_match(name: &str, pattern: &str) -> bool {
    glob_match::glob_match(pattern, name)
}

impl ToolRegistry for DefaultToolRegistry {
    fn register(&self, tool: Box<dyn Tool>, source: ToolSource) -> bool {
        let name = tool.name().to_string();
        use dashmap::mapref::entry::Entry;
        match self.tools.entry(name) {
            Entry::Occupied(_) => false,
            Entry::Vacant(entry) => {
                let arc: Arc<dyn Tool> = Arc::from(tool);
                let entry_meta = ToolEntry { source };
                entry.insert((arc, entry_meta));
                *self.cached_specs.write() = None;
                true
            }
        }
    }

    fn register_or_replace(&self, tool: Box<dyn Tool>, source: ToolSource) -> Option<ToolEntry> {
        self.register_or_replace(tool, source)
    }

    fn unregister_by_source(&self, source: &ToolSource) -> usize {
        self.unregister_by_source(source)
    }

    fn unregister(&self, name: &str) -> bool {
        if self.tools.remove(name).is_some() {
            *self.cached_specs.write() = None;
            true
        } else {
            false
        }
    }

    fn get_tool(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).and_then(|entry| {
            if self.is_tool_allowed(entry.key(), &entry.value().1.source) {
                Some(Arc::clone(&entry.value().0))
            } else {
                None
            }
        })
    }

    fn get_tool_unfiltered(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools
            .get(name)
            .map(|entry| Arc::clone(&entry.value().0))
    }

    fn tool_specs(&self) -> Vec<ToolSpec> {
        // Deferred MCP activation changes membership outside registry writes,
        // so bypass the spec cache while a gate is installed.
        if self.deferred_mcp.read().is_some() {
            return self.rebuild_specs();
        }
        // Fast path: return cached specs if available
        if let Some(specs) = self.cached_specs.read().as_ref() {
            return specs.clone();
        }
        // Slow path: rebuild under write lock to prevent stale-cache race
        let mut cache = self.cached_specs.write();
        // Double-check after acquiring write lock
        if let Some(ref specs) = *cache {
            return specs.clone();
        }
        let specs = self.rebuild_specs();
        *cache = Some(specs.clone());
        specs
    }

    fn get_entry(&self, name: &str) -> Option<ToolEntry> {
        self.tools.get(name).map(|entry| entry.value().1.clone())
    }

    fn tool_names(&self) -> Vec<String> {
        self.tools
            .iter()
            .filter(|entry| self.is_tool_allowed(entry.key(), &entry.value().1.source))
            .map(|entry| entry.key().clone())
            .collect()
    }

    fn all_tool_names(&self) -> Vec<String> {
        self.tools.iter().map(|entry| entry.key().clone()).collect()
    }

    fn is_tool_enabled(&self, name: &str) -> bool {
        self.tools
            .get(name)
            .map(|entry| self.is_tool_allowed(entry.key(), &entry.value().1.source))
            .unwrap_or(false)
    }

    fn is_call_allowed(&self, name: &str, arguments: &serde_json::Value) -> bool {
        let action = arguments.get("action").and_then(|value| value.as_str());
        if let Some(denied) = self.legacy_denied_actions.read().unwrap().get(name) {
            match action {
                Some(action) if denied.contains(action) => return false,
                None if !denied.is_empty() => return false,
                _ => {}
            }
        }
        if self
            .action_restricted_allowed
            .read()
            .unwrap()
            .contains(name)
        {
            let Some(action) = action else {
                return false;
            };
            return self
                .legacy_allowed_actions
                .read()
                .unwrap()
                .get(name)
                .is_some_and(|actions| actions.contains(action));
        }
        true
    }

    fn len(&self) -> usize {
        self.tools.len()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawseed_api::tool::{Tool, ToolResult};
    use clawseed_api::tool_context::ToolContext;
    use serde_json::Value;

    struct MockTool {
        name: String,
    }

    impl MockTool {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for MockTool {
        fn name(&self) -> &str {
            &self.name
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: Value,
            _ctx: &dyn ToolContext,
        ) -> anyhow::Result<ToolResult> {
            Ok(ToolResult {
                media: Vec::new(),
                success: true,
                output: "ok".into(),
                error: None,
                presentation: None,
            })
        }
    }

    #[test]
    fn legacy_filter_patterns_preserve_action_scope() {
        let reg = DefaultToolRegistry::with_filters(
            vec!["memory_store".into()],
            vec![],
            std::collections::HashMap::new(),
        );
        reg.register(Box::new(MockTool::new("memory")), ToolSource::BuiltIn);
        assert!(reg.get_tool("memory").is_some());
        assert!(reg.is_call_allowed("memory", &serde_json::json!({"action": "store"})));
        assert!(!reg.is_call_allowed("memory", &serde_json::json!({"action": "update"})));
        assert!(!reg.is_call_allowed("memory", &serde_json::json!({"action": "purge"})));
        assert!(!reg.is_call_allowed("memory", &serde_json::json!({})));

        let denied = DefaultToolRegistry::with_filters(
            vec![],
            vec!["plugin_create".into()],
            std::collections::HashMap::new(),
        );
        denied.register(Box::new(MockTool::new("plugin")), ToolSource::BuiltIn);
        assert!(denied.get_tool("plugin").is_some());
        assert!(!denied.is_call_allowed("plugin", &serde_json::json!({"action": "create"})));
        assert!(denied.is_call_allowed("plugin", &serde_json::json!({"action": "list"})));

        let wildcard = DefaultToolRegistry::with_filters(
            vec!["memory_*".into()],
            vec![],
            std::collections::HashMap::new(),
        );
        wildcard.register(Box::new(MockTool::new("memory")), ToolSource::BuiltIn);
        wildcard.register(
            Box::new(MockTool::new("memory_recall")),
            ToolSource::BuiltIn,
        );
        assert!(wildcard.is_call_allowed("memory", &serde_json::json!({"action": "purge"})));
        assert!(wildcard.get_tool("memory_recall").is_some());
    }

    #[test]
    fn specs_stay_identical_across_registries_replacement_and_filter_refresh() {
        let first = DefaultToolRegistry::new();
        let second = DefaultToolRegistry::new();
        for name in ["zeta", "alpha", "middle"] {
            first.register(Box::new(MockTool::new(name)), ToolSource::BuiltIn);
        }
        for name in ["middle", "alpha", "zeta"] {
            second.register(Box::new(MockTool::new(name)), ToolSource::BuiltIn);
        }
        let snapshot =
            |registry: &DefaultToolRegistry| serde_json::to_value(registry.tool_specs()).unwrap();
        assert_eq!(snapshot(&first), snapshot(&second));
        assert_eq!(
            first
                .tool_specs()
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "middle", "zeta"]
        );
        second.unregister("middle");
        second.register(Box::new(MockTool::new("middle")), ToolSource::BuiltIn);
        assert_eq!(snapshot(&first), snapshot(&second));
        first.update_filters(vec![], vec!["middle".into()]);
        second.update_filters(vec![], vec!["middle".into()]);
        assert_eq!(snapshot(&first), snapshot(&second));
    }

    #[test]
    fn allowed_tool_glob_can_gate_a_whole_mcp_server() {
        let registry = DefaultToolRegistry::with_filters(
            vec!["mcp__docs__*".into()],
            vec![],
            std::collections::HashMap::new(),
        );
        for name in [
            "mcp__docs__search",
            "mcp__docs__write",
            "mcp__other__search",
        ] {
            registry.register(
                Box::new(MockTool::new(name)),
                ToolSource::Mcp {
                    server: if name.contains("docs") {
                        "docs".into()
                    } else {
                        "other".into()
                    },
                },
            );
        }
        let names: Vec<String> = registry
            .tool_specs()
            .into_iter()
            .map(|spec| spec.name)
            .collect();
        assert_eq!(names, vec!["mcp__docs__search", "mcp__docs__write"]);
    }

    #[test]
    fn mcp_filters_match_short_names_and_do_not_allow_bypass() {
        let mut filters = std::collections::HashMap::new();
        filters.insert("docs".to_string(), vec!["search_*".to_string()]);
        let registry =
            DefaultToolRegistry::with_filters(vec![], vec!["*_secret".to_string()], filters);
        registry.register(
            Box::new(MockTool::new("mcp__docs__search_docs")),
            ToolSource::Mcp {
                server: "docs".into(),
            },
        );
        registry.register(
            Box::new(MockTool::new("mcp__docs__write_docs")),
            ToolSource::Mcp {
                server: "docs".into(),
            },
        );
        registry.register(
            Box::new(MockTool::new("mcp__docs__search_secret")),
            ToolSource::Mcp {
                server: "docs".into(),
            },
        );
        let names: Vec<String> = registry
            .tool_specs()
            .into_iter()
            .map(|spec| spec.name)
            .collect();
        assert_eq!(names, vec!["mcp__docs__search_docs"]);
        assert!(registry.is_tool_enabled("mcp__docs__search_docs"));
        assert!(!registry.is_tool_enabled("mcp__docs__write_docs"));
        assert!(!registry.is_tool_enabled("mcp__docs__search_secret"));
        assert!(registry.get_tool("mcp__docs__write_docs").is_none());
    }

    #[test]
    fn mcp_filters_support_negated_exclusions() {
        let mut filters = std::collections::HashMap::new();
        filters.insert("github".to_string(), vec!["!delete_repo".to_string()]);
        let registry = DefaultToolRegistry::with_filters(vec![], vec![], filters);
        registry.register(
            Box::new(MockTool::new("mcp__github__search")),
            ToolSource::Mcp {
                server: "github".into(),
            },
        );
        registry.register(
            Box::new(MockTool::new("mcp__github__delete_repo")),
            ToolSource::Mcp {
                server: "github".into(),
            },
        );
        assert!(registry.is_tool_enabled("mcp__github__search"));
        assert!(!registry.is_tool_enabled("mcp__github__delete_repo"));
    }

    #[test]
    fn deferred_mcp_gate_hides_tools_until_activated() {
        let registry = DefaultToolRegistry::new();
        registry.register(
            Box::new(MockTool::new("mcp__docs__search")),
            ToolSource::Mcp {
                server: "docs".into(),
            },
        );
        assert!(registry.is_tool_enabled("mcp__docs__search"));
        let gate = std::sync::Arc::new(crate::mcp::ActivatedToolSet::new());
        registry.set_deferred_mcp_gate(gate.clone());
        assert!(!registry.is_tool_enabled("mcp__docs__search"));
        assert!(registry.tool_specs().is_empty());
        gate.activate("mcp__docs__search");
        assert!(registry.is_tool_enabled("mcp__docs__search"));
        assert_eq!(registry.tool_specs().len(), 1);
    }

    #[test]
    fn test_register_and_lookup() {
        let registry = DefaultToolRegistry::new();
        assert!(registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn));
        assert!(!registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn)); // duplicate

        assert!(registry.get_tool("foo").is_some());
        assert!(registry.get_tool("bar").is_none());
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn test_unregister() {
        let registry = DefaultToolRegistry::new();
        registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn);
        assert!(registry.unregister("foo"));
        assert!(!registry.unregister("foo")); // already removed
        assert_eq!(registry.len(), 0);
    }

    #[test]
    fn test_register_or_replace() {
        let registry = DefaultToolRegistry::new();
        registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn);
        let old = registry.register_or_replace(
            Box::new(MockTool::new("foo")),
            ToolSource::Remote {
                session: "s1".into(),
            },
        );
        assert!(old.is_some());
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry.get_entry("foo").unwrap().source,
            ToolSource::Remote {
                session: "s1".into()
            }
        );
    }

    #[test]
    fn test_unregister_by_source() {
        let registry = DefaultToolRegistry::new();
        registry.register(Box::new(MockTool::new("a")), ToolSource::BuiltIn);
        registry.register(
            Box::new(MockTool::new("b")),
            ToolSource::Mcp {
                server: "svc".into(),
            },
        );
        registry.register(
            Box::new(MockTool::new("c")),
            ToolSource::Mcp {
                server: "svc".into(),
            },
        );
        registry.register(
            Box::new(MockTool::new("d")),
            ToolSource::Mcp {
                server: "other".into(),
            },
        );

        let removed = registry.unregister_by_source(&ToolSource::Mcp {
            server: "svc".into(),
        });
        assert_eq!(removed, 2);
        assert_eq!(registry.len(), 2);
        assert!(registry.get_tool("a").is_some());
        assert!(registry.get_tool("d").is_some());
    }

    #[test]
    fn test_tool_specs_cached() {
        let registry = DefaultToolRegistry::new();
        registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn);

        let specs1 = registry.tool_specs();
        let specs2 = registry.tool_specs();
        assert_eq!(specs1.len(), 1);
        assert_eq!(specs1[0].name, "foo");
        assert_eq!(specs1.len(), specs2.len());
    }

    #[test]
    fn test_register_all() {
        let registry = DefaultToolRegistry::new();
        let tools: Vec<Box<dyn Tool>> =
            vec![Box::new(MockTool::new("a")), Box::new(MockTool::new("b"))];
        let count = registry.register_all(tools, ToolSource::BuiltIn);
        assert_eq!(count, 2);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn test_tool_names() {
        let registry = DefaultToolRegistry::new();
        registry.register(Box::new(MockTool::new("foo")), ToolSource::BuiltIn);
        registry.register(Box::new(MockTool::new("bar")), ToolSource::BuiltIn);

        let mut names = registry.tool_names();
        names.sort();
        assert_eq!(names, vec!["bar", "foo"]);
    }

    #[test]
    fn test_denied_tool_not_returned_by_get_tool() {
        let registry = DefaultToolRegistry::with_filters(
            vec![],
            vec!["shell".to_string()],
            std::collections::HashMap::new(),
        );
        registry.register(Box::new(MockTool::new("calculator")), ToolSource::BuiltIn);
        registry.register(Box::new(MockTool::new("shell")), ToolSource::BuiltIn);

        assert!(registry.get_tool("calculator").is_some());
        assert!(
            registry.get_tool("shell").is_none(),
            "denied tool should not be returned by get_tool"
        );
    }

    #[test]
    fn test_denied_tool_excluded_from_tool_names() {
        let registry = DefaultToolRegistry::with_filters(
            vec![],
            vec!["shell".to_string()],
            std::collections::HashMap::new(),
        );
        registry.register(Box::new(MockTool::new("calculator")), ToolSource::BuiltIn);
        registry.register(Box::new(MockTool::new("shell")), ToolSource::BuiltIn);

        let names = registry.tool_names();
        assert_eq!(names, vec!["calculator"]);
    }

    #[test]
    fn test_allowed_tool_filter() {
        let registry = DefaultToolRegistry::with_filters(
            vec!["file_*".to_string()],
            vec![],
            std::collections::HashMap::new(),
        );
        registry.register(Box::new(MockTool::new("file_read")), ToolSource::BuiltIn);
        registry.register(Box::new(MockTool::new("shell")), ToolSource::BuiltIn);

        assert!(registry.get_tool("file_read").is_some());
        assert!(
            registry.get_tool("shell").is_none(),
            "non-allowed tool should not be returned"
        );
        assert_eq!(registry.tool_names(), vec!["file_read"]);
    }

    #[test]
    fn wildcard_allowed_tool_filter_includes_existing_and_future_tools() {
        let registry = DefaultToolRegistry::with_filters(
            vec!["*".to_string()],
            vec![],
            std::collections::HashMap::new(),
        );
        registry.register(Box::new(MockTool::new("todo_write")), ToolSource::BuiltIn);
        registry.register(Box::new(MockTool::new("shell")), ToolSource::BuiltIn);
        for name in registry.tool_names() {
            assert!(registry.is_tool_enabled(&name));
        }
        registry.register(Box::new(MockTool::new("future_tool")), ToolSource::BuiltIn);
        assert!(registry.get_tool("future_tool").is_some());
        assert!(registry.is_tool_enabled("future_tool"));
    }
}
