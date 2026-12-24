package dev.clawseed.sdk.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement

/** Snapshot of gateway runtime status and provider configuration. */
@Serializable
data class GatewayStatus(
    @SerialName("plugin_media_supported") val pluginMediaSupported: Boolean = false,
    val provider: String? = null,
    val model: String = "",
    val temperature: Double = 0.7,
    /** Legacy field — replaced by `memory` object. */
    @SerialName("memory_backend") val memoryBackend: String? = null,
    val paired: Boolean = false,
    @SerialName("gateway_port") val gatewayPort: Int = 0,
    val memory: MemoryStatus? = null,
    @SerialName("image_model_support") val imageModelSupport: String = "unknown",
)

/** Memory subsystem status from the gateway. */
@Serializable
data class MemoryStatus(
    val backend: String = "none",
    @SerialName("embedding_provider") val embeddingProvider: String = "none",
    @SerialName("embedding_model") val embeddingModel: String = "",
    @SerialName("embedding_dims") val embeddingDims: Int = 0,
    @SerialName("search_mode") val searchMode: String = "hybrid",
    val count: Int = 0,
    @SerialName("semantic_search_status") val semanticSearchStatus: String? = null,
    @SerialName("embedding_repair") val embeddingRepair: MemoryEmbeddingRepairStatus? = null,
)

/** Progress of repairing memory embeddings that do not match the active version. */
@Serializable
data class MemoryEmbeddingRepairStatus(
    val state: String = "idle",
    val processed: Int = 0,
    val total: Int = 0,
    val failed: Int = 0,
    val pending: Int = 0,
    val error: String? = null,
)

/** One configured LLM provider profile available to persona selection. */
@Serializable
data class ProviderInfo(
    val id: String = "",
    val name: String = "",
    @SerialName("base_url") val baseUrl: String? = null,
    val model: String? = null,
    val models: List<String> = emptyList(),
    val active: Boolean = false,
    @SerialName("reasoning_effort") val reasoningEffort: String = "auto",
    @SerialName("reasoning_levels") val reasoningLevels: List<String>? = null,
    @SerialName("wire_api") val wireApi: String? = null,
    val vision: String = "auto",
)

/** Description of one tool exposed by the gateway. */
@Serializable
data class ToolInfo(
    val name: String = "",
    val description: String = "",
    val enabled: Boolean = true,
    @SerialName("source_type") val sourceType: String = "builtin",
    val source: String? = null,
)

@Serializable
data class McpToolInfo(
    val name: String = "",
    val description: String = "",
    val enabled: Boolean = true,
)

/** One configured MCP server as reported by the gateway. */
@Serializable
data class McpServerInfo(
    val name: String = "",
    val enabled: Boolean = true,
    val transport: String = "stdio",
    val command: String? = null,
    val args: List<String> = emptyList(),
    val cwd: String? = null,
    val url: String? = null,
    @SerialName("env_configured") val envConfigured: Boolean = false,
    @SerialName("headers_configured") val headersConfigured: Boolean = false,
    @SerialName("configured_env") val configuredEnv: List<String> = emptyList(),
    @SerialName("configured_headers") val configuredHeaders: List<String> = emptyList(),
    @SerialName("tool_call_timeout_ms") val toolCallTimeoutMs: Long = 60_000,
    @SerialName("fail_on_startup_error") val failOnStartupError: Boolean = false,
    val status: String? = null,
    @SerialName("tool_count") val toolCount: Int = 0,
    @SerialName("supports_resources") val supportsResources: Boolean = false,
    @SerialName("supports_prompts") val supportsPrompts: Boolean = false,
    @SerialName("last_error") val lastError: String? = null,
    @SerialName("tool_filters") val toolFilters: List<String> = emptyList(),
    val tools: List<McpToolInfo> = emptyList(),
)

@Serializable
data class McpResourceInfo(
    val uri: String = "",
    val name: String = "",
    val description: String? = null,
    @SerialName("mimeType") val mimeType: String? = null,
)

@Serializable
data class McpResourceTemplateInfo(
    @SerialName("uriTemplate") val uriTemplate: String = "",
    val name: String = "",
    val description: String? = null,
    @SerialName("mimeType") val mimeType: String? = null,
)

@Serializable
data class McpResources(
    val resources: List<McpResourceInfo> = emptyList(),
    @SerialName("resource_templates") val resourceTemplates: List<McpResourceTemplateInfo> = emptyList(),
)

@Serializable
data class McpResourceContent(
    val uri: String = "",
    @SerialName("mime_type") val mimeType: String = "",
    val text: String? = null,
    @SerialName("blob_bytes") val blobBytes: Long? = null,
    val truncated: Boolean = false,
)

@Serializable
data class McpResourceRead(
    val contents: List<McpResourceContent> = emptyList(),
)

@Serializable
data class McpPromptArgument(
    val name: String = "",
    val description: String? = null,
    val required: Boolean = false,
)

@Serializable
data class McpPromptInfo(
    val name: String = "",
    val description: String? = null,
    val arguments: List<McpPromptArgument> = emptyList(),
)

@Serializable
data class McpPromptList(
    val prompts: List<McpPromptInfo> = emptyList(),
)

@Serializable
data class McpPromptMessage(
    val role: String = "user",
    val text: String = "",
    val truncated: Boolean = false,
)

@Serializable
data class McpPromptResult(
    val description: String? = null,
    val messages: List<McpPromptMessage> = emptyList(),
)

@Serializable
data class McpServerList(
    val enabled: Boolean = false,
    @SerialName("deferred_loading") val deferredLoading: Boolean = false,
    val servers: List<McpServerInfo> = emptyList(),
)

@Serializable
data class McpReconnectConfig(
    val enabled: Boolean = true,
    @SerialName("initial_delay_ms") val initialDelayMs: Long = 1_000,
    @SerialName("max_delay_ms") val maxDelayMs: Long = 30_000,
)

/** Create/update payload for an MCP server; null fields are omitted. */
@Serializable
data class McpServerInput(
    val name: String? = null,
    val enabled: Boolean? = null,
    val transport: String? = null,
    val command: String? = null,
    val args: List<String>? = null,
    val env: Map<String, String>? = null,
    val cwd: String? = null,
    val url: String? = null,
    val headers: Map<String, String>? = null,
    @SerialName("tool_call_timeout_ms") val toolCallTimeoutMs: Long? = null,
    @SerialName("fail_on_startup_error") val failOnStartupError: Boolean? = null,
    val reconnect: McpReconnectConfig? = null,
)

/** Discovered local Linux runtime plugin and its current load status. */
@Serializable
data class PluginInfo(
    @SerialName("plugin_id") val pluginId: String = "",
    val name: String? = null,
    val version: String? = null,
    val description: String? = null,
    val language: String? = null,
    val entry: String? = null,
    val path: String? = null,
    val enabled: Boolean = false,
    val status: String = "unknown",
    @SerialName("manifest_valid") val manifestValid: Boolean = false,
    @SerialName("validation_error") val validationError: String? = null,
)

/** Discovered plugin catalog, including the global plugin load policy. */
@Serializable
data class PluginCatalog(
    val enabled: Boolean = false,
    @SerialName("max_loaded") val maxLoaded: Int = 16,
    val allowed: List<String> = emptyList(),
    val denied: List<String> = emptyList(),
    val plugins: List<PluginInfo> = emptyList(),
)

/** Partial update for the gateway's [plugins] configuration section. */
@Serializable
data class PluginConfigPatch(
    val enabled: Boolean? = null,
    @SerialName("extra_roots") val extraRoots: List<String>? = null,
    @SerialName("max_loaded") val maxLoaded: Int? = null,
    val allowed: List<String>? = null,
    val denied: List<String>? = null,
)

/** Persisted plugin configuration returned after a patch. */
@Serializable
data class PluginConfigState(
    val status: String = "",
    val enabled: Boolean = false,
    @SerialName("extra_roots") val extraRoots: List<String> = emptyList(),
    @SerialName("max_loaded") val maxLoaded: Int = 16,
    val allowed: List<String> = emptyList(),
    val denied: List<String> = emptyList(),
    @SerialName("reload_required") val reloadRequired: Boolean = false,
)

/** A named persona (分身) returned by `/api/personas`. */
@Serializable
data class PersonaInfo(
    val name: String,
    @SerialName("is_persona") val isPersona: Boolean = false,
    @SerialName("has_identity") val hasIdentity: Boolean = false,
    @SerialName("has_system_prompt") val hasSystemPrompt: Boolean = false,
    @SerialName("memory_namespace") val memoryNamespace: String? = null,
    val provider: String? = null,
    @SerialName("allowed_tools") val allowedTools: List<String> = emptyList(),
    /** True when [allowedTools] is an explicit selection (empty means "no tools"). */
    @SerialName("tools_configured") val toolsConfigured: Boolean = false,
    @SerialName("denied_tools") val deniedTools: List<String> = emptyList(),
    @SerialName("denied_skills") val deniedSkills: List<String> = emptyList(),
    val model: String? = null,
    @SerialName("thinking_enabled") val thinkingEnabled: Boolean? = null,
    @SerialName("reasoning_effort") val reasoningEffort: String? = null,
    @SerialName("max_tool_iterations") val maxToolIterations: Int? = null,
    /** Global `[agent].max_tool_iterations`, shown when the persona inherits it. */
    @SerialName("inherited_max_tool_iterations") val inheritedMaxToolIterations: Int = 25,
    val vision: String? = null,
    val avatar: String? = null,
    val color: String? = null,
    /** Per-persona permission mode: readonly (default), supervised, or full. */
    @SerialName("permission_mode") val permissionMode: String = "readonly",
)

/** Full persona detail returned by `/api/personas/{name}`. */
@Serializable
data class PersonaDetail(
    val name: String,
    @SerialName("is_persona") val isPersona: Boolean = false,
    val identity: JsonElement? = null,
    @SerialName("has_identity") val hasIdentity: Boolean = false,
    @SerialName("system_prompt") val systemPrompt: String? = null,
    @SerialName("has_system_prompt") val hasSystemPrompt: Boolean = false,
    @SerialName("memory_namespace") val memoryNamespace: String? = null,
    val provider: String? = null,
    @SerialName("allowed_tools") val allowedTools: List<String> = emptyList(),
    /** True when [allowedTools] is an explicit selection (empty means "no tools"). */
    @SerialName("tools_configured") val toolsConfigured: Boolean = false,
    @SerialName("denied_tools") val deniedTools: List<String> = emptyList(),
    @SerialName("denied_skills") val deniedSkills: List<String> = emptyList(),
    val model: String? = null,
    @SerialName("thinking_enabled") val thinkingEnabled: Boolean? = null,
    @SerialName("reasoning_effort") val reasoningEffort: String? = null,
    @SerialName("max_tool_iterations") val maxToolIterations: Int? = null,
    /** Global `[agent].max_tool_iterations`, shown when the persona inherits it. */
    @SerialName("inherited_max_tool_iterations") val inheritedMaxToolIterations: Int = 25,
    val vision: String? = null,
    val avatar: String? = null,
    val color: String? = null,
    @SerialName("uses_provider_defaults") val usesProviderDefaults: Boolean = false,
    /** Per-persona permission mode: readonly (default), supervised, or full. */
    @SerialName("permission_mode") val permissionMode: String = "readonly",
)

/** Payload for creating or updating a persona. */
@Serializable
data class PersonaUpsert(
    val provider: String? = null,
    val identity: JsonElement? = null,
    @SerialName("system_prompt") val systemPrompt: String? = null,
    @SerialName("memory_namespace") val memoryNamespace: String? = null,
    @SerialName("allowed_tools") val allowedTools: List<String> = emptyList(),
    @SerialName("denied_tools") val deniedTools: List<String> = emptyList(),
    @SerialName("denied_skills") val deniedSkills: List<String> = emptyList(),
    val model: String? = null,
    @SerialName("thinking_enabled") val thinkingEnabled: Boolean? = null,
    @SerialName("reasoning_effort") val reasoningEffort: String? = null,
    @SerialName("max_tool_iterations") val maxToolIterations: Int? = null,
    val vision: String? = null,
    val avatar: String? = null,
    val color: String? = null,
    @SerialName("permission_mode") val permissionMode: String? = null,
)

/** Description of one skill available in the gateway. */
@Serializable
data class SkillInfo(
    val name: String = "",
    val description: String = "",
    val version: String = "",
    val enabled: Boolean = true,
    val triggers: List<String> = emptyList(),
    val permissions: List<String> = emptyList(),
    val builtin: Boolean = false,
)

/** Full skill detail including SKILL.md content, returned by /api/skills/{name}. */
@Serializable
data class SkillDetail(
    val name: String = "",
    val description: String = "",
    val version: String = "",
    val author: String? = null,
    val tags: List<String> = emptyList(),
    val permissions: List<String> = emptyList(),
    val content: String = "",
)

/** Health probe response returned by `/health`. */
@Serializable
data class HealthInfo(
    val status: String = "",
    val version: String? = null,
)

/** Response from the `/webhook` synchronous execution endpoint. */
@Serializable
data class WebhookResponse(
    val response: String = "",
    val model: String = "",
    @SerialName("session_id") val sessionId: String? = null,
)
