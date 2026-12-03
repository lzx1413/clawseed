package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.ProfileCategory
import dev.clawseed.sdk.core.model.ProfileImportStrategy
import dev.clawseed.sdk.core.model.ProfileStatus
import dev.clawseed.sdk.core.model.UserProfileImportItem
import dev.clawseed.sdk.core.model.UserProfilePatch
import dev.clawseed.sdk.core.model.UserProfileUpsert
import dev.clawseed.sdk.core.model.UserProfileChangePlanRequest
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class GatewayClientUserProfileTest {
    private val itemJson = """
        {
          "id":"item-1","user_id":"owner","key":"preference.language","value":"zh-CN",
          "category":"preference","confidence":0.95,"source":"inferred","status":"active",
          "evidence_session_id":"session-1","expires_at":null,
          "created_at":"2026-07-16T00:00:00Z","updated_at":"2026-07-16T00:00:00Z","version":1
        }
    """.trimIndent()

    @Test
    fun mutationsScopeSameKeyToItsOwnNamespaceAndKeepMetadata() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = GatewayClient(server.url("").toString().trimEnd('/'))
            val first = dev.clawseed.sdk.core.model.MemoryEntry("id-a", "shared/key", "before", "daily",
                "2026-05-01", sessionId = "session-a", namespace = "persona-a", importance = 0.8)
            val second = first.copy(id = "id-b", namespace = "persona-b")
            for (entry in listOf(first, second)) {
                server.enqueue(MockResponse().setBody("{}"))
                client.updateMemory(entry, "updated").getOrThrow()
                val body = Json.parseToJsonElement(server.takeRequest().body.readUtf8()).jsonObject
                assertEquals(JsonPrimitive(entry.namespace), body["namespace"])
                assertEquals(JsonPrimitive(entry.key), body["key"])
                assertEquals(JsonPrimitive("session-a"), body["session_id"])
                assertEquals(JsonPrimitive(0.8), body["importance"])
                server.enqueue(MockResponse().setBody("""{"deleted":true}"""))
                client.deleteMemory(entry).getOrThrow()
                val request = server.takeRequest()
                assertEquals("DELETE", request.method)
                assertEquals("/api/memory/shared%2Fkey?namespace=${entry.namespace}", request.path)
            }
        }
    }

    @Test
    fun readsAndCreatesProfileItemsWithAuthentication() = runTest {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setBody("""{"user_id":"owner","version":1,"items":[$itemJson]}"""))
            server.enqueue(MockResponse().setResponseCode(201).setBody(itemJson))
            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")

            val profile = client.userProfile().getOrThrow()
            assertEquals("preference.language", profile.items.single().key)
            assertEquals("zh-CN", profile.items.single().value.toString().trim('"'))
            val importItem = UserProfileImportItem.from(profile.items.single())
            assertEquals(ProfileStatus.ACTIVE, importItem.status)
            assertEquals(0.95, importItem.confidence)
            assertEquals("session-1", importItem.evidenceSessionId)
            val getRequest = server.takeRequest()
            assertEquals("/api/users/me/profile", getRequest.path)
            assertEquals("Bearer token-1", getRequest.getHeader("Authorization"))

            client.upsertUserProfileItem(
                UserProfileUpsert(
                    key = "preference.language",
                    value = JsonPrimitive("zh-CN"),
                    category = ProfileCategory.PREFERENCE,
                ),
            ).getOrThrow()
            val postRequest = server.takeRequest()
            assertEquals("POST", postRequest.method)
            val payload = Json.parseToJsonElement(postRequest.body.readUtf8()).toString()
            assertTrue(payload.contains("\"category\":\"preference\""))
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun rejectsDeletesAndClearsProfileItems() = runTest {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setBody(itemJson.replace("\"active\"", "\"rejected\"")))
            server.enqueue(MockResponse().setBody("""{"deleted":true}"""))
            server.enqueue(MockResponse().setBody("""{"deleted":3}"""))
            server.enqueue(MockResponse().setBody("""{"imported":2,"skipped":1}"""))
            val client = GatewayClient(server.url("").toString().trimEnd('/'), null)

            client.patchUserProfileItem(
                "item-1",
                UserProfilePatch(status = ProfileStatus.REJECTED),
            ).getOrThrow()
            val patchRequest = server.takeRequest()
            assertEquals("PATCH", patchRequest.method)
            assertEquals("/api/users/me/profile/items/item-1", patchRequest.path)
            assertTrue(patchRequest.body.readUtf8().contains("\"status\":\"rejected\""))

            client.deleteUserProfileItem("item-1").getOrThrow()
            assertEquals("DELETE", server.takeRequest().method)
            assertEquals(3, client.clearUserProfile().getOrThrow())
            assertEquals("/api/users/me/profile", server.takeRequest().path)

            val imported = client.importUserProfile(
                items = listOf(
                    UserProfileImportItem(
                        key = "preference.language",
                        value = JsonPrimitive("zh-CN"),
                        category = ProfileCategory.PREFERENCE,
                        confidence = 0.95,
                        status = ProfileStatus.REJECTED,
                        evidenceSessionId = "session-1",
                    ),
                ),
                strategy = ProfileImportStrategy.APPEND,
            ).getOrThrow()
            assertEquals(2, imported.imported)
            assertEquals(1, imported.skipped)
            val importRequest = server.takeRequest()
            assertEquals("PUT", importRequest.method)
            assertEquals("/api/users/me/profile/import", importRequest.path)
            val importPayload = importRequest.body.readUtf8()
            assertTrue(importPayload.contains("\"strategy\":\"append\""))
            assertTrue(importPayload.contains("\"status\":\"rejected\""))
            assertTrue(!importPayload.contains("\"source\""))
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun createsAppliesAndUndoesChangePlansAndScopesMemoryQuery() = runTest {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(
                MockResponse().setBody(
                    """{"plan_id":"plan-1","expected_profile_version":1,"affected_items":[$itemJson],"actions":[],"summary":"Delete one item","requires_confirmation":true,"expires_at":"2026-07-16T00:10:00Z"}""",
                ),
            )
            server.enqueue(MockResponse().setBody("""{"profile_version":2,"operation_id":"op-1","affected":1,"skipped":0}"""))
            server.enqueue(MockResponse().setBody("""{"profile_version":3,"operation_id":"undo-1","affected":1,"skipped":0}"""))
            server.enqueue(MockResponse().setBody("""{"entries":[]}"""))
            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")

            val action = buildJsonObject {
                put("action", "delete")
                put("item_id", "item-1")
            }
            val plan = client.createUserProfileChangePlan(
                UserProfileChangePlanRequest(listOf(action)),
            ).getOrThrow()
            assertEquals("plan-1", plan.planId)
            assertTrue(server.takeRequest().body.readUtf8().contains("\"item_id\":\"item-1\""))

            assertEquals("op-1", client.applyUserProfileChangePlan("plan-1").getOrThrow().operationId)
            assertEquals("/api/users/me/profile/change-plans/plan-1/apply", server.takeRequest().path)
            assertEquals(3, client.undoUserProfileOperation("op-1").getOrThrow().profileVersion)
            assertEquals("/api/users/me/profile/operations/op-1/undo", server.takeRequest().path)

            client.memories(query = "Rust language", namespace = "persona-a").getOrThrow()
            assertEquals(
                "/api/memory?query=Rust%20language&namespace=persona-a",
                server.takeRequest().path,
            )
        } finally {
            server.shutdown()
        }
    }
}
