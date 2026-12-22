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

/** A2A remote agent configuration endpoint response. */
@Serializable
data class A2aAgentList(
    val enabled: Boolean = false,
    val agents: List<A2aAgentEntry> = emptyList(),
    @SerialName("allow_private_hosts") val allowPrivateHosts: List<String> = emptyList(),
    @SerialName("allowed_domains") val allowedDomains: List<String> = emptyList(),
    @SerialName("auth_profiles") val authProfiles: List<A2aAuthProfile> = emptyList(),
)

@Serializable
data class A2aAuthProfile(
    val name: String = "",
    val kind: String = "",
)

@Serializable
data class A2aAgentEntry(
    val id: String = "",
    val name: String = "",
    @SerialName("agent_card_url") val agentCardUrl: String = "",
    @SerialName("trust_level") val trustLevel: String = "personal",
    @SerialName("allowed_skills") val allowedSkills: List<String> = emptyList(),
    @SerialName("auth_profile") val authProfile: String? = null,
    @SerialName("max_task_secs") val maxTaskSecs: Long = 900,
    val card: A2aAgentCard? = null,
    @SerialName("card_fetched_at") val cardFetchedAt: String? = null,
    @SerialName("last_error") val lastError: A2aAgentError? = null,
)

@Serializable
data class A2aAgentCard(
    val name: String = "",
    val description: String = "",
    val version: String = "",
    val skills: List<A2aSkill> = emptyList(),
    val capabilities: A2aCapabilities? = null,
)

@Serializable
data class A2aCapabilities(
    val streaming: Boolean = false,
    @SerialName("pushNotifications") val pushNotifications: Boolean = false,
)

@Serializable
data class A2aSkill(
    val id: String = "",
    val name: String = "",
    val description: String = "",
)

@Serializable
data class A2aAgentError(
    val category: String = "",
    val message: String = "",
    val at: String? = null,
)

@Serializable
data class A2aAgentResponse(
    val status: String = "",
    val agent: A2aAgentEntry? = null,
)

@Serializable
data class A2aAgentCreateRequest(
    @SerialName("agent_card_url") val agentCardUrl: String,
    val id: String? = null,
    val name: String? = null,
    @SerialName("trust_level") val trustLevel: String? = null,
    @SerialName("allowed_skills") val allowedSkills: List<String>? = null,
    @SerialName("auth_profile") val authProfile: String? = null,
    @SerialName("max_task_secs") val maxTaskSecs: Long? = null,
)

@Serializable
data class A2aAgentUpdateRequest(
    val name: String? = null,
    @SerialName("trust_level") val trustLevel: String? = null,
    @SerialName("allowed_skills") val allowedSkills: List<String>? = null,
    @SerialName("auth_profile") val authProfile: String? = null,
    @SerialName("max_task_secs") val maxTaskSecs: Long? = null,
)

/** Persisted local delegated A2A task record. */
@Serializable
data class A2aTaskRecord(
    @SerialName("task_id") val taskId: String = "",
    @SerialName("request_id") val requestId: String = "",
    @SerialName("remote_task_id") val remoteTaskId: String? = null,
    @SerialName("context_id") val contextId: String? = null,
    @SerialName("agent_id") val agentId: String = "",
    val skill: String = "",
    val state: String = "",
    @SerialName("created_at_ms") val createdAtMs: Long = 0,
    @SerialName("updated_at_ms") val updatedAtMs: Long = 0,
    @SerialName("remote_task") val remoteTask: A2aRemoteTask? = null,
    @SerialName("result_text") val resultText: String? = null,
    @SerialName("last_error") val lastError: String? = null,
    val progress: String? = null,
    val approval: A2aApprovalInfo? = null,
)

@Serializable
data class A2aApprovalInfo(
    val nonce: String = "",
    @SerialName("action_summary") val actionSummary: String = "",
    @SerialName("agent_id") val agentId: String = "",
    val skill: String = "",
    @SerialName("expires_at_ms") val expiresAtMs: Long = 0,
    @SerialName("decided_at_ms") val decidedAtMs: Long? = null,
    val decision: String? = null,
    val reason: String? = null,
)

@Serializable
data class A2aRemoteTask(
    val id: String = "",
    @SerialName("contextId") val contextId: String? = null,
    val status: A2aTaskStatus? = null,
    val artifacts: List<A2aArtifact> = emptyList(),
)

@Serializable
data class A2aTaskStatus(
    val state: String = "",
    val message: A2aMessage? = null,
)

@Serializable
data class A2aMessage(
    @SerialName("messageId") val messageId: String = "",
    val role: String = "",
    val parts: List<A2aPart> = emptyList(),
)

@Serializable
data class A2aPart(
    val text: String? = null,
    val url: String? = null,
    val filename: String? = null,
)

@Serializable
data class A2aArtifact(
    @SerialName("artifactId") val artifactId: String = "",
    val name: String? = null,
    val parts: List<A2aPart> = emptyList(),
)

@Serializable
data class A2aTaskEvent(
    val seq: Long = 0,
    @SerialName("task_id") val taskId: String = "",
    val kind: String = "",
    val state: String? = null,
    val message: String? = null,
    @SerialName("created_at_ms") val createdAtMs: Long = 0,
)

@Serializable
data class A2aTaskList(
    val tasks: List<A2aTaskRecord> = emptyList(),
)

@Serializable
data class A2aTaskDetail(
    val task: A2aTaskRecord? = null,
    val events: List<A2aTaskEvent> = emptyList(),
)

@Serializable
data class A2aTaskResponse(
    val status: String = "",
    val task: A2aTaskRecord? = null,
)

@Serializable
data class A2aTaskInputRequest(
    val message: String = "",
    @SerialName("auth_retry") val authRetry: Boolean = false,
)

@Serializable
data class A2aTaskApproveRequest(
    val nonce: String? = null,
)

@Serializable
data class A2aTaskRejectRequest(
    val reason: String? = null,
    val nonce: String? = null,
)
