package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.GatewayStatus
import dev.clawseed.sdk.core.model.DirectoryListing
import dev.clawseed.sdk.core.model.HealthInfo
import dev.clawseed.sdk.core.model.PersonaDetail
import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.PersonaUpsert
import dev.clawseed.sdk.core.model.ProviderInfo
import dev.clawseed.sdk.core.model.SessionMessage
import dev.clawseed.sdk.core.model.SessionHistory
import dev.clawseed.sdk.core.model.SessionRuntimeState
import dev.clawseed.sdk.core.model.SessionSummary
import dev.clawseed.sdk.core.model.SkillDetail
import dev.clawseed.sdk.core.model.SkillInfo
import dev.clawseed.sdk.core.model.ToolInfo
import dev.clawseed.sdk.core.model.UserProfile
import dev.clawseed.sdk.core.model.UserProfileImportItem
import dev.clawseed.sdk.core.model.UserProfileImportRequest
import dev.clawseed.sdk.core.model.UserProfileImportResult
import dev.clawseed.sdk.core.model.UserProfileItem
import dev.clawseed.sdk.core.model.UserProfilePatch
import dev.clawseed.sdk.core.model.UserProfileUpsert
import dev.clawseed.sdk.core.model.UserProfileSearchRequest
import dev.clawseed.sdk.core.model.UserProfileSearchResult
import dev.clawseed.sdk.core.model.UserProfileChangePlanRequest
import dev.clawseed.sdk.core.model.UserProfileChangePlan
import dev.clawseed.sdk.core.model.UserProfileMutationResult
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import dev.clawseed.sdk.core.model.MemoryEntry
import dev.clawseed.sdk.core.model.MediaRef
import okio.buffer
import okio.sink
import dev.clawseed.sdk.core.model.MemoryEntries
import dev.clawseed.sdk.core.model.MemoryOrganizationResult
import dev.clawseed.sdk.core.model.MemoryRepairResult
import dev.clawseed.sdk.core.model.KnowledgeCaptureRequest
import dev.clawseed.sdk.core.model.KnowledgeEntities
import dev.clawseed.sdk.core.model.KnowledgeEvidence
import dev.clawseed.sdk.core.model.KnowledgeMutationResult
import dev.clawseed.sdk.core.model.KnowledgeOutboxStats
import dev.clawseed.sdk.core.model.KnowledgeRelations
import dev.clawseed.sdk.core.model.KnowledgeRelateRequest
import dev.clawseed.sdk.core.model.KnowledgeSearchRequest
import dev.clawseed.sdk.core.model.KnowledgeStats
import dev.clawseed.sdk.core.model.PluginConfigPatch
import dev.clawseed.sdk.core.model.PluginConfigState
import dev.clawseed.sdk.core.model.PluginCatalog
import dev.clawseed.sdk.core.model.PluginInfo
import dev.clawseed.sdk.core.model.McpServerInfo
import dev.clawseed.sdk.core.model.McpServerInput
import dev.clawseed.sdk.core.model.McpServerList
import dev.clawseed.sdk.core.model.McpToolInfo
import dev.clawseed.sdk.core.model.McpResources
import dev.clawseed.sdk.core.model.McpResourceRead
import dev.clawseed.sdk.core.model.McpPromptList
import dev.clawseed.sdk.core.model.McpPromptResult
import dev.clawseed.sdk.core.model.ProfileImportStrategy
import dev.clawseed.sdk.core.model.WebhookResponse
import dev.clawseed.sdk.core.model.WorkspaceInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

private const val CLAWSEED_USER_AGENT = "clawseed-android/1.0"

/**
 * OpenCode Go's chat endpoint lives under `/inference/go/openai/v1`, but its
 * model catalog is served from `/inference/go/v1/models`.
 */
internal fun openCodeGoModelsUrl(baseUrl: String): String? {
    val marker = "/inference/go/"
    val index = baseUrl.indexOf(marker)
    if (index < 0) return null
    return baseUrl.substring(0, index) + "/inference/go/v1/models"
}

private const val HEADER_HEX = "0123456789ABCDEF"

/** Percent-encodes a UTF-8 header value: HTTP headers must be visible ASCII. */
internal fun percentEncodeHeader(value: String): String {
    val builder = StringBuilder()
    for (byte in value.toByteArray(Charsets.UTF_8)) {
        val code = byte.toInt() and 0xFF
        if (code in 0x21..0x7E && code != '%'.code && code != '+'.code) {
            builder.append(code.toChar())
        } else {
            builder.append('%').append(HEADER_HEX[code shr 4]).append(HEADER_HEX[code and 0x0F])
        }
    }
    return builder.toString()
}

/** One-shot body that streams from an InputStream and aborts past a ceiling. */
private class StreamRequestBody(
    private val input: java.io.InputStream,
    private val type: okhttp3.MediaType,
    private val maxBytes: Long,
) : okhttp3.RequestBody() {
    override fun contentType(): okhttp3.MediaType = type
    override fun contentLength(): Long = -1L
    override fun isOneShot(): Boolean = true

    override fun writeTo(sink: okio.BufferedSink) {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            total += read
            if (total > maxBytes) throw java.io.IOException("Media exceeds $maxBytes bytes")
            sink.write(buffer, 0, read)
        }
    }
}

/**
 * Lightweight REST client for the ClawSeed gateway HTTP API.
 */
class GatewayClient(
    /** Base HTTP URL for the target gateway. */
    val baseUrl: String,
    /** Supplies the bearer token used for authenticated requests. */
    val authTokenProvider: () -> String? = { null },
    httpClient: OkHttpClient = defaultHttpClient(),
) {
    /** Convenience constructor for callers that use a fixed bearer token. */
    constructor(
        baseUrl: String,
        authToken: String?,
        httpClient: OkHttpClient = defaultHttpClient(),
    ) : this(baseUrl, { authToken }, httpClient)

    private val client = httpClient
    private val json = Json { ignoreUnknownKeys = true }

    private fun Request.Builder.addAuth(): Request.Builder {
        authTokenProvider()?.let { addHeader("Authorization", "Bearer $it") }
        return this
    }

    private suspend fun execute(request: Request): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val resp = client.newCall(request).execute()
            val body = resp.body?.string() ?: ""
            if (!resp.isSuccessful) {
                throw GatewayApiException(resp.code, GatewayApiException.parseErrorCode(body), "HTTP ${resp.code}: $body")
            }
            body
        }
    }

    // ── media v2 ──────────────────────────────────────────────
    // Everything is addressed by opaque media id; no server path is accepted.

    private fun sessionUrl(sessionId: String): okhttp3.HttpUrl.Builder =
        baseUrl.trimEnd('/').toHttpUrl().newBuilder()
            .addPathSegment("api").addPathSegment("sessions").addPathSegment(sessionId)

    /** Immutable bytes URL: cache by media id, which never changes content. */
    fun mediaUrl(sessionId: String, mediaId: String): String = sessionUrl(sessionId)
        .addPathSegment("media").addPathSegment(mediaId).build().toString()

    fun mediaThumbUrl(sessionId: String, mediaId: String): String = sessionUrl(sessionId)
        .addPathSegment("media").addPathSegment(mediaId).addPathSegment("thumb").build().toString()

    /** Path-mode workspace snapshots (`wm_*`) are served from their own route. */
    fun workspaceMediaUrl(sessionId: String, wmId: String): String = sessionUrl(sessionId)
        .addPathSegment("workspace-media").addPathSegment(wmId).build().toString()

    /** Uploads bytes and returns the durable identity used by messages and cards. */
    suspend fun uploadMedia(
        sessionId: String,
        bytes: ByteArray,
        name: String? = null,
        mime: String? = null,
    ): Result<MediaRef> =
        uploadMediaStream(sessionId, bytes.inputStream(), name, mime, bytes.size.toLong())

    /**
     * Streams a payload without buffering it in memory. [maxBytes] is enforced
     * while writing, so an oversized selection aborts early. The display name is
     * percent-encoded because header values must be ASCII.
     */
    suspend fun uploadMediaStream(
        sessionId: String,
        input: java.io.InputStream,
        name: String?,
        mime: String?,
        maxBytes: Long,
    ): Result<MediaRef> = withContext(Dispatchers.IO) {
        runCatching {
            require(maxBytes > 0) { "Media limit must be positive" }
            val body = StreamRequestBody(
                input,
                (mime ?: "application/octet-stream").toMediaType(),
                maxBytes,
            )
            val request = Request.Builder()
                .url(sessionUrl(sessionId).addPathSegment("media").build())
                .addAuth()
                .post(body)
                .apply {
                    name?.takeIf { it.isNotBlank() }?.let {
                        addHeader("X-Media-Name", percentEncodeHeader(it))
                    }
                }
                .build()
            json.decodeFromString<MediaRef>(execute(request).getOrThrow())
        }
    }

    /** Reads media bytes with a hard ceiling; use [mediaUrl] for large streams. */
    suspend fun readMedia(sessionId: String, mediaId: String, maxBytes: Long): Result<ByteArray> =
        withContext(Dispatchers.IO) {
            runCatching {
                val request = Request.Builder().url(mediaUrl(sessionId, mediaId)).addAuth().build()
                client.newCall(request).execute().use { response ->
                    check(response.isSuccessful) { "Media unavailable (HTTP ${response.code})" }
                    val body = checkNotNull(response.body) { "Media response is empty" }
                    // Bounded copy: InputStream.readNBytes needs API 33, minSdk is 26.
                    val source = body.source()
                    val buffer = okio.Buffer()
                    var total = 0L
                    while (total <= maxBytes) {
                        val read = source.read(buffer, 64L * 1024)
                        if (read == -1L) break
                        total += read
                    }
                    require(total <= maxBytes) { "Media response is too large" }
                    buffer.readByteArray()
                }
            }
        }

    /** Album listing for a session, newest first. */
    suspend fun listMedia(sessionId: String): Result<List<MediaRef>> = withContext(Dispatchers.IO) {
        runCatching {
            val request = Request.Builder()
                .url(sessionUrl(sessionId).addPathSegment("media").build()).addAuth().build()
            val element = json.parseToJsonElement(execute(request).getOrThrow()).jsonObject
            element["media"]?.jsonArray.orEmpty().map {
                json.decodeFromJsonElement(MediaRef.serializer(), it)
            }
        }
    }

    /** Drops this session's reference; repeated calls stay successful. */
    suspend fun deleteMedia(sessionId: String, mediaId: String): Result<Unit> {
        val request = Request.Builder().url(mediaUrl(sessionId, mediaId)).addAuth().delete().build()
        return execute(request).map {}
    }

    /**
     * Streams media bytes into [target] without buffering the whole object, so a
     * large video can be saved to the system album. Returns the bytes written.
     */
    suspend fun downloadMedia(
        sessionId: String,
        mediaId: String,
        target: java.io.File,
        maxBytes: Long,
    ): Result<Long> = withContext(Dispatchers.IO) {
        runCatching {
            require(maxBytes > 0) { "Media limit must be positive" }
            val request = Request.Builder().url(mediaUrl(sessionId, mediaId)).addAuth().build()
            client.newCall(request).execute().use { response ->
                check(response.isSuccessful) { "Media unavailable (HTTP ${response.code})" }
                val body = checkNotNull(response.body) { "Media response is empty" }
                val output = target.sink().buffer()
                var total = 0L
                try {
                    val chunk = okio.Buffer()
                    while (true) {
                        val read = body.source().read(chunk, 64L * 1024)
                        if (read == -1L) break
                        total += read
                        require(total <= maxBytes) { "Media response is too large" }
                        output.write(chunk, read)
                    }
                    output.flush()
                } finally {
                    output.close()
                }
                total
            }
        }
    }

    /** Calls the unauthenticated `/health` endpoint. */
    suspend fun health(): Result<HealthInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/health").build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<HealthInfo>(body)
        }
    }

    /** Retrieves gateway runtime status and provider metadata. */
    suspend fun status(): Result<GatewayStatus> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/status").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<GatewayStatus>(body)
        }
    }

    /** Active background commands, independent of chat generation lifetime. */
    suspend fun activeBackgroundJobCount(): Result<Int> {
        val request = Request.Builder().url("$baseUrl/api/background-jobs").addAuth().build()
        return execute(request).mapCatching { body ->
            val count = json.parseToJsonElement(body).jsonObject["active_count"]
                ?.jsonPrimitive?.content?.toIntOrNull()
            require(count != null && count >= 0) { "Invalid background job count" }
            count
        }
    }

    /** Lists persisted sessions known to the gateway. */
    suspend fun sessions(): Result<List<SessionSummary>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/sessions").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["sessions"]?.jsonArray ?: return@runCatching emptyList()
            arr.map { json.decodeFromJsonElement(SessionSummary.serializer(), it) }
        }
    }

    /** Loads stored message history for one session. */
    suspend fun sessionMessages(sessionId: String): Result<List<SessionMessage>> =
        sessionHistory(sessionId).map { it.messages }

    /** Loads persisted history together with its `history_version` watermark. */
    suspend fun sessionHistory(sessionId: String): Result<SessionHistory> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/sessions/$sessionId/messages").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["messages"]?.jsonArray
            val messages = arr?.map {
                val obj = it.jsonObject
                val normalized = buildJsonObject {
                    obj.forEach { (key, value) ->
                        // Gateway emits numeric row ids; normalize to the SDK's string id.
                        if (key == "id" && value !is JsonNull) {
                            put(key, JsonPrimitive(value.jsonPrimitive.content))
                        } else {
                            put(key, value)
                        }
                    }
                }
                val message = json.decodeFromJsonElement(SessionMessage.serializer(), normalized)
                val id = obj["id"]?.jsonPrimitive?.contentOrNull
                if (message.id == null && id != null) message.copy(id = id) else message
            } ?: emptyList()
            SessionHistory(
                messages = messages,
                historyVersion = element["history_version"]?.jsonPrimitive?.longOrNull ?: 0,
            )
        }
    }

    /** Runtime-authoritative session state, including epoch/seq/history_version. */
    suspend fun sessionState(sessionId: String): Result<SessionRuntimeState> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/sessions/$sessionId/state").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            SessionRuntimeState(
                sessionId = element["session_id"]?.jsonPrimitive?.contentOrNull ?: sessionId,
                state = element["state"]?.jsonPrimitive?.contentOrNull ?: "idle",
                epoch = element["epoch"]?.jsonPrimitive?.contentOrNull,
                seq = element["seq"]?.jsonPrimitive?.longOrNull,
                turnId = element["turn_id"]?.jsonPrimitive?.contentOrNull,
                historyVersion = element["history_version"]?.jsonPrimitive?.longOrNull ?: 0,
            )
        }
    }

    /** Renames an existing session. */
    suspend fun renameSession(sessionId: String, name: String): Result<Unit> =
        updateSession(sessionId, name = name)

    /**
     * Partially updates session metadata (name, archived, pinned).
     * Only the non-null arguments are sent, matching the gateway PATCH contract.
     */
    suspend fun updateSession(
        sessionId: String,
        name: String? = null,
        archived: Boolean? = null,
        pinned: Boolean? = null,
        taskBound: Boolean? = null,
    ): Result<Unit> {
        val payload = buildJsonObject {
            name?.let { put("name", JsonPrimitive(it)) }
            archived?.let { put("archived", JsonPrimitive(it)) }
            pinned?.let { put("pinned", JsonPrimitive(it)) }
            taskBound?.let { put("task_bound", JsonPrimitive(it)) }
        }
        val req = Request.Builder()
            .url("$baseUrl/api/sessions/$sessionId")
            .addAuth()
            .patch(payload.toString().toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Permanently deletes a session from the gateway. */
    suspend fun deleteSession(sessionId: String): Result<Unit> {
        val req = Request.Builder().url("$baseUrl/api/sessions/$sessionId").addAuth().delete().build()
        return execute(req).map {}
    }

    /** Lists directories registered as workspaces on the gateway. */
    suspend fun workspaces(): Result<List<WorkspaceInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/workspaces").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["workspaces"]?.jsonArray ?: return@runCatching emptyList()
            arr.map { json.decodeFromJsonElement(WorkspaceInfo.serializer(), it) }
        }
    }

    /** Registers a directory as a workspace; a duplicate path returns the existing entry. */
    suspend fun createWorkspace(path: String, title: String? = null): Result<WorkspaceInfo> {
        val payload = buildJsonObject {
            put("path", JsonPrimitive(path))
            title?.takeIf { it.isNotBlank() }?.let { put("title", JsonPrimitive(it)) }
        }
        val req = Request.Builder()
            .url("$baseUrl/api/workspaces")
            .addAuth()
            .post(payload.toString().toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { body ->
            val element = json.parseToJsonElement(body).jsonObject["workspace"]
                ?: error("Missing workspace in response")
            json.decodeFromJsonElement(WorkspaceInfo.serializer(), element)
        }
    }

    /** Updates the display title of a registered workspace. */
    suspend fun renameWorkspace(workspaceId: String, title: String): Result<WorkspaceInfo> {
        val payload = buildJsonObject { put("title", JsonPrimitive(title)) }
        val req = Request.Builder()
            .url("$baseUrl/api/workspaces/$workspaceId")
            .addAuth()
            .patch(payload.toString().toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { body ->
            val element = json.parseToJsonElement(body).jsonObject["workspace"]
                ?: error("Missing workspace in response")
            json.decodeFromJsonElement(WorkspaceInfo.serializer(), element)
        }
    }

    /** Unregisters a workspace; files on disk are kept. */
    suspend fun deleteWorkspace(workspaceId: String): Result<Unit> {
        val req = Request.Builder().url("$baseUrl/api/workspaces/$workspaceId").addAuth().delete().build()
        return execute(req).map {}
    }

    /** Lists sessions bound to one workspace (same shape as [sessions]). */
    suspend fun workspaceSessions(workspaceId: String): Result<List<SessionSummary>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/workspaces/$workspaceId/sessions").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["sessions"]?.jsonArray ?: return@runCatching emptyList()
            arr.map { json.decodeFromJsonElement(SessionSummary.serializer(), it) }
        }
    }

    /**
     * Browses subdirectories of [path] on the gateway host. The gateway requires
     * a non-blank path: null/blank omits the query parameter and is rejected with
     * 400 WORKSPACE_INVALID, so callers should pass a known workspace path.
     */
    suspend fun directories(path: String? = null): Result<DirectoryListing> = withContext(Dispatchers.IO) {
        runCatching {
            val url = baseUrl.toHttpUrl().newBuilder()
                .addPathSegments("api/directories")
                .apply { path?.takeIf { it.isNotBlank() }?.let { addQueryParameter("path", it) } }
                .build()
            val req = Request.Builder().url(url).addAuth().build()
            json.decodeFromString<DirectoryListing>(execute(req).getOrThrow())
        }
    }

    /** Requests abortion of the current generation for a session. */
    suspend fun abortSession(sessionId: String): Result<Unit> {
        val req = Request.Builder()
            .url("$baseUrl/api/sessions/$sessionId/abort")
            .addAuth()
            .post("{}".toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Retrieves the current gateway TOML configuration as plain text. */
    suspend fun config(): Result<String> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/config").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            element["content"]?.jsonPrimitive?.content ?: ""
        }
    }

    /** Replaces the gateway TOML configuration with [toml]. */
    suspend fun updateConfig(toml: String): Result<Unit> {
        val req = Request.Builder()
            .url("$baseUrl/api/config")
            .addAuth()
            .put(toml.toRequestBody(TOML_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Retrieves the authenticated user's structured profile. */
    suspend fun userProfile(): Result<UserProfile> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/users/me/profile").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<UserProfile>(body)
        }
    }

    /** Creates or replaces one explicit profile key. */
    suspend fun upsertUserProfileItem(input: UserProfileUpsert): Result<UserProfileItem> {
        val payload = json.encodeToString(UserProfileUpsert.serializer(), input)
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile")
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileItem>(it) }
    }

    /** Updates one profile item, including rejecting an inferred value. */
    suspend fun patchUserProfileItem(
        itemId: String,
        patch: UserProfilePatch,
    ): Result<UserProfileItem> {
        val encodedId = java.net.URLEncoder.encode(itemId, "UTF-8")
        val payload = json.encodeToString(UserProfilePatch.serializer(), patch)
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/items/$encodedId")
            .addAuth()
            .patch(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileItem>(it) }
    }

    /** Permanently deletes one profile item. */
    suspend fun deleteUserProfileItem(itemId: String): Result<Unit> {
        val encodedId = java.net.URLEncoder.encode(itemId, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/items/$encodedId")
            .addAuth()
            .delete()
            .build()
        return execute(req).map {}
    }

    /** Permanently deletes all profile items for the authenticated user. */
    suspend fun clearUserProfile(): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder()
                .url("$baseUrl/api/users/me/profile")
                .addAuth()
                .delete()
                .build()
            val body = execute(req).getOrThrow()
            json.parseToJsonElement(body).jsonObject["deleted"]?.jsonPrimitive?.content?.toInt()
                ?: 0
        }
    }

    /** Atomically imports a profile backup using the requested conflict strategy. */
    suspend fun importUserProfile(
        items: List<UserProfileImportItem>,
        strategy: ProfileImportStrategy,
    ): Result<UserProfileImportResult> {
        val payload = json.encodeToString(
            UserProfileImportRequest.serializer(),
            UserProfileImportRequest(strategy = strategy, items = items),
        )
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/import")
            .addAuth()
            .put(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileImportResult>(it) }
    }

    suspend fun searchUserProfile(request: UserProfileSearchRequest): Result<List<UserProfileItem>> {
        val payload = json.encodeToString(UserProfileSearchRequest.serializer(), request)
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/search")
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching {
            json.decodeFromString<UserProfileSearchResult>(it).items
        }
    }

    suspend fun createUserProfileChangePlan(
        request: UserProfileChangePlanRequest,
    ): Result<UserProfileChangePlan> {
        val payload = json.encodeToString(UserProfileChangePlanRequest.serializer(), request)
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/change-plans")
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileChangePlan>(it) }
    }

    suspend fun applyUserProfileChangePlan(planId: String): Result<UserProfileMutationResult> {
        val encoded = java.net.URLEncoder.encode(planId, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/change-plans/$encoded/apply")
            .addAuth()
            .post(ByteArray(0).toRequestBody(null))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileMutationResult>(it) }
    }

    suspend fun undoUserProfileOperation(operationId: String): Result<UserProfileMutationResult> {
        val encoded = java.net.URLEncoder.encode(operationId, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/users/me/profile/operations/$encoded/undo")
            .addAuth()
            .post(ByteArray(0).toRequestBody(null))
            .build()
        return execute(req).mapCatching { json.decodeFromString<UserProfileMutationResult>(it) }
    }

    suspend fun memories(
        query: String? = null,
        category: String? = null,
        namespace: String? = null,
        persona: String? = null,
    ): Result<MemoryEntries> = withContext(Dispatchers.IO) {
        runCatching {
            val url = baseUrl.toHttpUrl().newBuilder()
                .addPathSegments("api/memory")
                .apply {
                    query?.takeIf(String::isNotBlank)?.let { addQueryParameter("query", it) }
                    category?.let { addQueryParameter("category", it) }
                    namespace?.let { addQueryParameter("namespace", it) }
                    persona?.let { addQueryParameter("persona", it) }
                }
                .build()
            val body = execute(Request.Builder().url(url).addAuth().build()).getOrThrow()
            json.decodeFromString<MemoryEntries>(body)
        }
    }

    suspend fun updateMemory(entry: MemoryEntry, content: String): Result<Unit> {
        val body = buildJsonObject {
            put("namespace", JsonPrimitive(entry.namespace))
            put("key", JsonPrimitive(entry.key))
            put("content", JsonPrimitive(content))
            put("category", JsonPrimitive(entry.category))
            entry.sessionId?.let { put("session_id", JsonPrimitive(it)) }
            entry.importance?.let { put("importance", JsonPrimitive(it)) }
        }
        return execute(Request.Builder().url("$baseUrl/api/memory").addAuth()
            .post(body.toString().toRequestBody("application/json".toMediaType())).build()).map { Unit }
    }

    suspend fun deleteMemory(entry: MemoryEntry): Result<Unit> {
        val url = baseUrl.toHttpUrl().newBuilder().addPathSegments("api/memory")
            .addPathSegment(entry.key).addQueryParameter("namespace", entry.namespace).build()
        return execute(Request.Builder().url(url).addAuth().delete().build()).map { Unit }
    }

    suspend fun organizeMemories(): Result<MemoryOrganizationResult> = withContext(Dispatchers.IO) {
        runCatching {
            val body = execute(Request.Builder().url("$baseUrl/api/memory/organize").addAuth().post("".toRequestBody("application/json".toMediaType())).build()).getOrThrow()
            json.decodeFromString<MemoryOrganizationResult>(body)
        }
    }

    suspend fun repairMemoryEmbeddings(): Result<MemoryRepairResult> = withContext(Dispatchers.IO) {
        runCatching {
            val body = execute(
                Request.Builder()
                    .url("$baseUrl/api/memory/embeddings/repair")
                    .addAuth()
                    .post("".toRequestBody("application/json".toMediaType()))
                    .build()
            ).getOrThrow()
            json.decodeFromString<MemoryRepairResult>(body)
        }
    }

    private fun knowledgeUrl(
        path: String,
        namespace: String? = null,
        persona: String? = null,
    ): okhttp3.HttpUrl = baseUrl.toHttpUrl().newBuilder()
        .addPathSegments("api/users/me/knowledge")
        .apply {
            path.takeIf(String::isNotBlank)?.let { addPathSegments(it) }
            namespace?.takeIf(String::isNotBlank)?.let { addQueryParameter("namespace", it) }
            persona?.takeIf(String::isNotBlank)?.let { addQueryParameter("persona", it) }
        }
        .build()

    /** Captures an entity and its Evidence in the selected knowledge namespace. */
    suspend fun captureKnowledge(
        request: KnowledgeCaptureRequest,
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeMutationResult> {
        val payload = json.encodeToString(KnowledgeCaptureRequest.serializer(), request)
        val req = Request.Builder()
            .url(knowledgeUrl("", namespace, persona))
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<KnowledgeMutationResult>(it) }
    }

    /** Searches visible entities by title, normalized name, or Evidence excerpt. */
    suspend fun searchKnowledge(
        request: KnowledgeSearchRequest = KnowledgeSearchRequest(),
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeEntities> {
        val payload = json.encodeToString(KnowledgeSearchRequest.serializer(), request)
        val req = Request.Builder()
            .url(knowledgeUrl("search", namespace, persona))
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<KnowledgeEntities>(it) }
    }

    /** Adds a typed relationship between two entities. */
    suspend fun relateKnowledge(
        request: KnowledgeRelateRequest,
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeMutationResult> {
        val payload = json.encodeToString(KnowledgeRelateRequest.serializer(), request)
        val req = Request.Builder()
            .url(knowledgeUrl("relate", namespace, persona))
            .addAuth()
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<KnowledgeMutationResult>(it) }
    }

    /** Returns visible entity and relation counts. */
    suspend fun knowledgeStats(
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeStats> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url(knowledgeUrl("stats", namespace, persona)).addAuth().build()
            json.decodeFromString<KnowledgeStats>(execute(req).getOrThrow())
        }
    }

    /** Returns one-hop relationships for an entity. */
    suspend fun knowledgeRelations(
        entityId: String,
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeRelations> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(entityId, "UTF-8")
            val req = Request.Builder()
                .url(knowledgeUrl("entities/$encoded/relations", namespace, persona))
                .addAuth()
                .build()
            json.decodeFromString<KnowledgeRelations>(execute(req).getOrThrow())
        }
    }

    /** Retrieves the Evidence excerpt backing a knowledge record. */
    suspend fun knowledgeEvidence(
        evidenceId: String,
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeEvidence> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(evidenceId, "UTF-8")
            val req = Request.Builder()
                .url(knowledgeUrl("evidence/$encoded", namespace, persona))
                .addAuth()
                .build()
            json.decodeFromString<KnowledgeEvidence>(execute(req).getOrThrow())
        }
    }

    /** Returns durable extraction queue state for the selected namespace. */
    suspend fun knowledgeOutbox(
        namespace: String? = null,
        persona: String? = null,
    ): Result<KnowledgeOutboxStats> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url(knowledgeUrl("outbox", namespace, persona)).addAuth().build()
            json.decodeFromString<KnowledgeOutboxStats>(execute(req).getOrThrow())
        }
    }

    /** Retrieves personality files (SOUL.md, etc.) from the gateway. */
    suspend fun personality(): Result<Map<String, String>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/personality").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val filesObj = element["files"]?.jsonObject ?: return@runCatching emptyMap()
            filesObj.mapValues { it.value.jsonPrimitive.content }
        }
    }

    /** Lists named personas (分身) configured on the gateway. */
    suspend fun personas(): Result<List<PersonaInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/personas").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["personas"]?.jsonArray ?: return@runCatching emptyList()
            json.decodeFromJsonElement(
                kotlinx.serialization.builtins.ListSerializer(PersonaInfo.serializer()),
                arr,
            )
        }
    }

    /** Retrieves full detail for one named persona. */
    suspend fun persona(name: String): Result<PersonaDetail> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(name, "UTF-8")
            val req = Request.Builder().url("$baseUrl/api/personas/$encoded").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromJsonElement(PersonaDetail.serializer(), json.parseToJsonElement(body).jsonObject)
        }
    }

    /** Creates or replaces one named persona's override fields. */
    suspend fun upsertPersona(name: String, persona: PersonaUpsert): Result<Unit> {
        val encoded = java.net.URLEncoder.encode(name, "UTF-8")
        val payload = json.encodeToString(PersonaUpsert.serializer(), persona)
        val req = Request.Builder()
            .url("$baseUrl/api/personas/$encoded")
            .addAuth()
            .put(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Deletes a named persona entry. */
    suspend fun deletePersona(name: String): Result<Unit> {
        val encoded = java.net.URLEncoder.encode(name, "UTF-8")
        val req = Request.Builder().url("$baseUrl/api/personas/$encoded").addAuth().delete().build()
        return execute(req).map {}
    }

    /** Updates personality files on the gateway. */
    suspend fun updatePersonality(files: Map<String, String>): Result<Unit> {
        val jsonBuilder = buildString {
            append("{\"files\":{")
            files.entries.forEachIndexed { i, (k, v) ->
                if (i > 0) append(",")
                append(kotlinx.serialization.json.Json.encodeToString(kotlinx.serialization.serializer<String>(), k))
                append(":")
                append(kotlinx.serialization.json.Json.encodeToString(kotlinx.serialization.serializer<String>(), v))
            }
            append("}}")
        }
        val req = Request.Builder()
            .url("$baseUrl/api/personality")
            .addAuth()
            .put(jsonBuilder.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Lists the tools currently available in the gateway runtime. */
    suspend fun tools(): Result<List<ToolInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/tools").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["tools"]?.jsonArray ?: return@runCatching emptyList()
            arr.map { json.decodeFromJsonElement(ToolInfo.serializer(), it) }
        }
    }

    /** Lists discovered local Linux runtime plugins and manifest validation state. */
    suspend fun plugins(): Result<List<PluginInfo>> = withContext(Dispatchers.IO) {
        pluginCatalog().map { it.plugins }
    }

    /** Lists discovered plugins together with the global plugin load policy. */
    suspend fun pluginCatalog(): Result<PluginCatalog> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/plugins").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<PluginCatalog>(body)
        }
    }

    /** Updates only the plugin section of the gateway configuration. */
    suspend fun updatePluginConfig(patch: PluginConfigPatch): Result<PluginConfigState> {
        val payload = json.encodeToString(PluginConfigPatch.serializer(), patch)
        val req = Request.Builder()
            .url("$baseUrl/api/plugins/config")
            .addAuth()
            .patch(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).mapCatching { json.decodeFromString<PluginConfigState>(it) }
    }

    /** Deletes a workspace-local plugin and returns the updated plugin policy. */
    suspend fun deletePlugin(pluginId: String): Result<PluginConfigState> {
        val encoded = java.net.URLEncoder.encode(pluginId, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/plugins/$encoded")
            .addAuth()
            .delete()
            .build()
        return execute(req).mapCatching { json.decodeFromString<PluginConfigState>(it) }
    }

    /** Lists configured MCP servers with connection state and tool counts. */
    suspend fun mcpServers(): Result<McpServerList> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/mcp/servers").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<McpServerList>(body)
        }
    }

    /** Adds one MCP server; the gateway persists config and connects it. */
    suspend fun createMcpServer(input: McpServerInput): Result<McpServerInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = json.encodeToString(McpServerInput.serializer(), input)
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers")
                .addAuth()
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            parseMcpServer(body)
        }
    }

    /** Updates an MCP server; omitted fields keep their stored values. */
    suspend fun updateMcpServer(name: String, input: McpServerInput): Result<McpServerInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = json.encodeToString(McpServerInput.serializer(), input)
            val encoded = java.net.URLEncoder.encode(name, "UTF-8")
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded")
                .addAuth()
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            parseMcpServer(body)
        }
    }

    /** Deletes an MCP server and disconnects its tools. */
    suspend fun deleteMcpServer(name: String): Result<Unit> = withContext(Dispatchers.IO) {
        val encoded = java.net.URLEncoder.encode(name, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/mcp/servers/$encoded")
            .addAuth()
            .delete()
            .build()
        execute(req).map {}
    }

    /** Reconnects an MCP server and returns its refreshed status. */
    suspend fun reconnectMcpServer(name: String): Result<McpServerInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(name, "UTF-8")
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/reconnect")
                .addAuth()
                .post("{}".toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            parseMcpServer(body)
        }
    }

    /** Enables or disables one discovered MCP tool via gateway tool filters. */
    suspend fun toggleMcpTool(server: String, tool: String, enabled: Boolean): Result<McpServerInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val payload = kotlinx.serialization.json.buildJsonObject {
                put("tool", kotlinx.serialization.json.JsonPrimitive(tool))
                put("enabled", kotlinx.serialization.json.JsonPrimitive(enabled))
            }.toString()
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/tools")
                .addAuth()
                .patch(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            parseMcpServer(body)
        }
    }

    /** Replaces raw per-server MCP tool filter patterns. */
    suspend fun setMcpToolFilters(server: String, filters: List<String>): Result<McpServerInfo> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val payload = kotlinx.serialization.json.buildJsonObject {
                put("filters", kotlinx.serialization.json.JsonArray(filters.map { kotlinx.serialization.json.JsonPrimitive(it) }))
            }.toString()
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/tool-filters")
                .addAuth()
                .put(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            parseMcpServer(body)
        }
    }

    /** Lists resources and resource templates exposed by one MCP server. */
    suspend fun mcpResources(server: String): Result<McpResources> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/resources")
                .addAuth()
                .build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<McpResources>(body)
        }
    }

    /** Reads and previews one MCP resource by URI. */
    suspend fun readMcpResource(server: String, uri: String): Result<McpResourceRead> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val payload = kotlinx.serialization.json.buildJsonObject {
                put("uri", kotlinx.serialization.json.JsonPrimitive(uri))
            }.toString()
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/resources/read")
                .addAuth()
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<McpResourceRead>(body)
        }
    }

    /** Lists prompts exposed by one MCP server. */
    suspend fun mcpPrompts(server: String): Result<McpPromptList> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/prompts")
                .addAuth()
                .build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<McpPromptList>(body)
        }
    }

    /** Renders one MCP prompt with string arguments. */
    suspend fun getMcpPrompt(
        server: String,
        name: String,
        arguments: Map<String, String>,
    ): Result<McpPromptResult> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(server, "UTF-8")
            val payload = kotlinx.serialization.json.buildJsonObject {
                put("name", kotlinx.serialization.json.JsonPrimitive(name))
                put("arguments", kotlinx.serialization.json.buildJsonObject {
                    arguments.forEach { (key, value) ->
                        put(key, kotlinx.serialization.json.JsonPrimitive(value))
                    }
                })
            }.toString()
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/servers/$encoded/prompts/get")
                .addAuth()
                .post(payload.toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            json.decodeFromString<McpPromptResult>(body)
        }
    }

    /** Reconnects all configured MCP servers. */
    suspend fun reloadMcpServers(): Result<List<McpServerInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder()
                .url("$baseUrl/api/mcp/reload")
                .addAuth()
                .post("{}".toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val servers = element["servers"]?.jsonArray ?: return@runCatching emptyList()
            servers.map { json.decodeFromJsonElement(McpServerInfo.serializer(), it) }
        }
    }

    private fun parseMcpServer(body: String): McpServerInfo {
        val element = json.parseToJsonElement(body).jsonObject
        val server = element["server"] ?: error("missing server in response")
        return json.decodeFromJsonElement(McpServerInfo.serializer(), server)
    }

    /** Lists the skills currently available in the gateway runtime. */
    suspend fun skills(): Result<List<SkillInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/skills").addAuth().build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            val arr = element["skills"]?.jsonArray ?: return@runCatching emptyList()
            arr.map { json.decodeFromJsonElement(SkillInfo.serializer(), it) }
        }
    }

    /** Reloads the skill index from disk and returns the new count. */
    suspend fun reloadSkills(): Result<Int> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder()
                .url("$baseUrl/api/skills/reload")
                .addAuth()
                .post("{}".toRequestBody(JSON_MEDIA_TYPE))
                .build()
            val body = execute(req).getOrThrow()
            val element = json.parseToJsonElement(body).jsonObject
            element["skills_count"]?.jsonPrimitive?.content?.toInt() ?: 0
        }
    }

    /** Retrieves full skill detail (including SKILL.md content) by name. */
    suspend fun skill(name: String): Result<SkillDetail> = withContext(Dispatchers.IO) {
        runCatching {
            val encoded = java.net.URLEncoder.encode(name, "UTF-8")
            val req = Request.Builder().url("$baseUrl/api/skills/$encoded").addAuth().build()
            val body = execute(req).getOrThrow()
            json.decodeFromJsonElement(SkillDetail.serializer(), json.parseToJsonElement(body).jsonObject)
        }
    }

    /** Updates the SKILL.md content for a skill by name. */
    suspend fun updateSkill(name: String, content: String): Result<Unit> {
        val encoded = java.net.URLEncoder.encode(name, "UTF-8")
        val payload = json.encodeToString(
            kotlinx.serialization.serializer<Map<String, String>>(),
            mapOf("content" to content),
        )
        val req = Request.Builder()
            .url("$baseUrl/api/skills/$encoded")
            .addAuth()
            .put(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return execute(req).map {}
    }

    /** Deletes a workspace-local skill by name. The gateway refuses built-in skills. */
    suspend fun deleteSkill(name: String): Result<Unit> {
        val encoded = java.net.URLEncoder.encode(name, "UTF-8")
        val req = Request.Builder()
            .url("$baseUrl/api/skills/$encoded")
            .addAuth()
            .delete()
            .build()
        return execute(req).map {}
    }

    /** Lists models through the gateway provider proxy endpoint. */
    suspend fun models(provider: String? = null): Result<List<String>> = withContext(Dispatchers.IO) {
        runCatching {
            val url = "$baseUrl/api/provider/models".toHttpUrl().newBuilder().apply {
                provider?.takeIf { it.isNotBlank() }?.let { addQueryParameter("provider", it) }
            }.build()
            val req = Request.Builder().url(url).addAuth().build()
            val longClient = client.newBuilder()
                .connectTimeout(10, java.util.concurrent.TimeUnit.SECONDS)
                .readTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
                .build()
            val resp = longClient.newCall(req).execute()
            val body = resp.body?.string() ?: ""
            if (!resp.isSuccessful) throw Exception("HTTP ${resp.code}: ${body.take(200)}")
            parseModelsResponse(body)
        }
    }

    /** Lists all configured provider profiles for persona-level routing. */
    suspend fun providers(): Result<List<ProviderInfo>> = withContext(Dispatchers.IO) {
        runCatching {
            val req = Request.Builder().url("$baseUrl/api/providers").addAuth().build()
            val body = execute(req).getOrThrow()
            val root = json.parseToJsonElement(body).jsonObject
            json.decodeFromJsonElement(
                ListSerializer(ProviderInfo.serializer()),
                root["providers"]?.jsonArray ?: kotlinx.serialization.json.JsonArray(emptyList()),
            )
        }
    }

    /** Query optional balances for a draft URL/key, or reuse its saved key when null. */
    suspend fun providerBalance(
        providerBaseUrl: String,
        apiKey: String?,
    ): Result<dev.clawseed.sdk.core.model.ProviderBalance> = withContext(Dispatchers.IO) {
        runCatching {
            val payload = buildJsonObject {
                put("base_url", JsonPrimitive(providerBaseUrl))
                apiKey?.let { put("api_key", JsonPrimitive(it)) }
            }
            val request = Request.Builder().url("$baseUrl/api/provider/balance")
                .addAuth().post(payload.toString().toRequestBody(JSON_MEDIA_TYPE)).build()
            client.newCall(request).execute().use { response ->
                if (!response.isSuccessful) throw Exception("HTTP ${response.code}")
                json.decodeFromString<dev.clawseed.sdk.core.model.ProviderBalance>(response.body?.string().orEmpty())
            }
        }
    }

    /** Lists models directly from a provider-compatible `/models` endpoint. */
    suspend fun fetchProviderModels(
        providerBaseUrl: String,
        apiKey: String,
        anthropic: Boolean = false,
    ): Result<List<String>> = withContext(Dispatchers.IO) {
        runCatching {
            val base = providerBaseUrl.trimEnd('/')
            val openCodeGoUrl = openCodeGoModelsUrl(base)
            val url = when {
                anthropic -> base.removeSuffix("/v1") + "/v1/models"
                openCodeGoUrl != null -> openCodeGoUrl
                else -> "$base/models"
            }
            val reqBuilder = Request.Builder().url(url)
            if (openCodeGoUrl != null) {
                reqBuilder.header("User-Agent", CLAWSEED_USER_AGENT)
            }
            if (anthropic) reqBuilder.header("anthropic-version", "2023-06-01")
            if (apiKey.isNotBlank()) {
                if (anthropic) reqBuilder.header("x-api-key", apiKey)
                else reqBuilder.header("Authorization", "Bearer $apiKey")
            }
            val longClient = client.newBuilder()
                .connectTimeout(10, java.util.concurrent.TimeUnit.SECONDS)
                .readTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
                .build()
            val resp = longClient.newCall(reqBuilder.build()).execute()
            val body = resp.body?.string() ?: ""
            if (!resp.isSuccessful) throw Exception("HTTP ${resp.code}: ${body.take(200)}")
            parseModelsResponse(body)
        }
    }

    /** Synthesizes one MiMo TTS segment through the authenticated gateway. */
    suspend fun synthesizeTts(
        text: String,
        model: String = "mimo-v2.5-tts",
        voice: String = "Chloe",
        instructions: String? = null,
        format: String = "wav",
    ): Result<ByteArray> = try {
        require(text.isNotBlank()) { "TTS text must not be blank" }
        val payload = buildJsonObject {
            put("text", JsonPrimitive(text))
            put("model", JsonPrimitive(model))
            put("voice", JsonPrimitive(voice))
            put("format", JsonPrimitive(format))
            instructions?.takeIf { it.isNotBlank() }?.let {
                put("instructions", JsonPrimitive(it))
            }
        }
        val request = Request.Builder()
            .url("$baseUrl/api/tts")
            .addAuth()
            .post(payload.toString().toRequestBody(JSON_MEDIA_TYPE))
            .build()
        val longClient = client.newBuilder()
            .connectTimeout(10, java.util.concurrent.TimeUnit.SECONDS)
            .readTimeout(60, java.util.concurrent.TimeUnit.SECONDS)
            .build()
        val bytes = suspendCancellableCoroutine<ByteArray> { continuation ->
            val call = longClient.newCall(request)
            continuation.invokeOnCancellation { call.cancel() }
            call.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) {
                    if (continuation.isActive) continuation.resumeWithException(e)
                }

                override fun onResponse(call: Call, response: Response) {
                    val result = runCatching {
                        response.use { resp ->
                            val body = resp.body ?: throw IllegalStateException("TTS response is empty")
                            val bytes = body.bytes()
                            if (!resp.isSuccessful) {
                                val detail = bytes.toString(Charsets.UTF_8).take(300)
                                throw GatewayApiException(
                                    resp.code,
                                    GatewayApiException.parseErrorCode(detail),
                                    "HTTP ${resp.code}: $detail",
                                )
                            }
                            if (bytes.isEmpty()) throw IllegalStateException("TTS response is empty")
                            if (bytes.size > 16 * 1024 * 1024) {
                                throw IllegalStateException("TTS response is too large")
                            }
                            bytes
                        }
                    }
                    if (continuation.isActive) {
                        result.fold(
                            onSuccess = { continuation.resume(it) },
                            onFailure = { continuation.resumeWithException(it) },
                        )
                    }
                }
            })
        }
        Result.success(bytes)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        Result.failure(error)
    }

    /** Sends a message to the `/webhook` synchronous execution endpoint. */
    suspend fun webhook(
        message: String,
        sessionId: String? = null,
    ): Result<WebhookResponse> = withContext(Dispatchers.IO) {
        runCatching {
            val body = """{"message":${kotlinx.serialization.json.Json.encodeToString(kotlinx.serialization.serializer<String>(), message)}}"""
            val reqBuilder = Request.Builder()
                .url("$baseUrl/webhook")
                .addAuth()
                .post(body.toRequestBody(JSON_MEDIA_TYPE))
            sessionId?.let { reqBuilder.addHeader("X-Session-Id", it) }
            val longClient = client.newBuilder()
                .connectTimeout(10, java.util.concurrent.TimeUnit.SECONDS)
                .readTimeout(300, java.util.concurrent.TimeUnit.SECONDS)
                .build()
            val resp = longClient.newCall(reqBuilder.build()).execute()
            val respBody = resp.body?.string() ?: ""
            if (!resp.isSuccessful) throw Exception("HTTP ${resp.code}: ${respBody.take(200)}")
            json.decodeFromString<WebhookResponse>(respBody)
        }
    }

    private fun parseModelsResponse(body: String): List<String> {
        val element = json.parseToJsonElement(body).jsonObject
        val data = (element["data"] ?: element["models"])?.jsonArray ?: throw Exception("Missing model catalog")
        return data.mapNotNull { item ->
            when (item) {
                is JsonPrimitive -> item.content
                is kotlinx.serialization.json.JsonObject -> (item["id"] ?: item["name"])?.jsonPrimitive?.content
                else -> null
            }
        }.distinct()
            .filter { it.isNotBlank() }
            .sorted()
    }

    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
        private val TOML_MEDIA_TYPE = "text/plain; charset=utf-8".toMediaType()

        /** Creates the default HTTP client used by [GatewayClient]. */
        fun defaultHttpClient(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(5, java.util.concurrent.TimeUnit.SECONDS)
            .readTimeout(10, java.util.concurrent.TimeUnit.SECONDS)
            .build()
    }
}
