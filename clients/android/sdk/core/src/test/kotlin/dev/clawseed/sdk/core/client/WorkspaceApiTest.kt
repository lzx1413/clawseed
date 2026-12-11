package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.SessionSummary
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class WorkspaceApiTest {

    private val workspaceJson = """
        {"id":"ws_1","path":"/data/workspace","title":"Main","created_at":"2026-12-01T00:00:00Z","updated_at":"2026-12-01T00:00:00Z"}
    """.trimIndent()

    @Test
    fun listsWorkspacesWithAuthentication() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(MockResponse().setBody("""{"workspaces":[$workspaceJson]}"""))
            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")

            val workspaces = client.workspaces().getOrThrow()
            assertEquals(1, workspaces.size)
            assertEquals("ws_1", workspaces[0].id)
            assertEquals("/data/workspace", workspaces[0].path)
            assertEquals("Main", workspaces[0].title)

            val request = server.takeRequest()
            assertEquals("/api/workspaces", request.path)
            assertEquals("Bearer token-1", request.getHeader("Authorization"))
        }
    }

    @Test
    fun createsWorkspaceWithTitleAndParsesEcho() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(MockResponse().setBody("""{"workspace":$workspaceJson}"""))
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            val created = client.createWorkspace("/data/workspace", "Main").getOrThrow()
            assertEquals("ws_1", created.id)

            val request = server.takeRequest()
            assertEquals("POST", request.method)
            assertEquals("/api/workspaces", request.path)
            val body = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
            assertEquals("/data/workspace", body["path"]?.jsonPrimitive?.content)
            assertEquals("Main", body["title"]?.jsonPrimitive?.content)
        }
    }

    @Test
    fun createsWorkspaceWithoutTitleOmitsTheField() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(MockResponse().setBody("""{"workspace":$workspaceJson}"""))
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            client.createWorkspace("/data/workspace").getOrThrow()
            val body = Json.parseToJsonElement(server.takeRequest().body.readUtf8()).jsonObject
            assertNull(body["title"])
        }
    }

    @Test
    fun renamesAndUnregistersWorkspaces() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            server.enqueue(MockResponse().setBody("""{"workspace":$workspaceJson}"""))
            client.renameWorkspace("ws_1", "Renamed").getOrThrow()
            val patch = server.takeRequest()
            assertEquals("PATCH", patch.method)
            assertEquals("/api/workspaces/ws_1", patch.path)
            assertEquals("Renamed", Json.parseToJsonElement(patch.body.readUtf8()).jsonObject["title"]?.jsonPrimitive?.content)

            server.enqueue(MockResponse().setBody("""{"deleted":true}"""))
            client.deleteWorkspace("ws_1").getOrThrow()
            val delete = server.takeRequest()
            assertEquals("DELETE", delete.method)
            assertEquals("/api/workspaces/ws_1", delete.path)
        }
    }

    @Test
    fun listsWorkspaceSessions() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(
                MockResponse().setBody(
                    """{"sessions":[{"session_id":"s1","name":"Chat","workspace_id":"ws_1","workspace_title":"Main","cwd":"/data/workspace"}]}""",
                ),
            )
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            val sessions = client.workspaceSessions("ws_1").getOrThrow()
            assertEquals("s1", sessions.single().id)
            assertEquals("ws_1", sessions.single().workspaceId)
            assertEquals("Main", sessions.single().workspaceTitle)
            assertEquals("/data/workspace", sessions.single().cwd)
            assertEquals("/api/workspaces/ws_1/sessions", server.takeRequest().path)
        }
    }

    @Test
    fun browsesDirectoriesWithPathQuery() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(
                MockResponse().setBody(
                    """{"path":"/data","directories":[{"name":"workspace","path":"/data/workspace"}]}""",
                ),
            )
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            val listing = client.directories("/data").getOrThrow()
            assertEquals("/data", listing.path)
            assertEquals("workspace", listing.directories.single().name)
            assertEquals("/data/workspace", listing.directories.single().path)
            assertEquals("/api/directories?path=%2Fdata", server.takeRequest().path)
        }
    }

    @Test
    fun sessionListParsesOptionalWorkspaceFieldsAndToleratesLegacyEntries() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(
                MockResponse().setBody(
                    """{"sessions":[
                        {"session_id":"new","workspace_id":"ws_1","workspace_title":"Main","cwd":"/data/workspace"},
                        {"session_id":"legacy"}
                    ]}""",
                ),
            )
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            val sessions = client.sessions().getOrThrow()
            assertEquals("ws_1", sessions[0].workspaceId)
            assertEquals("Main", sessions[0].workspaceTitle)
            assertEquals("/data/workspace", sessions[0].cwd)
            assertNull(sessions[1].workspaceId)
            assertNull(sessions[1].workspaceTitle)
            assertNull(sessions[1].cwd)
        }
    }

    @Test
    fun deleteSessionSurfacesHttpStatusAndErrorCode() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = GatewayClient(server.url("").toString().trimEnd('/'))

            server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"SESSION_NOT_FOUND"}"""))
            val gone = client.deleteSession("s1").exceptionOrNull() as GatewayApiException
            assertEquals(404, gone.httpCode)
            assertEquals("SESSION_NOT_FOUND", gone.errorCode)
            assertTrue(gone.message!!.startsWith("HTTP 404:"))

            server.enqueue(MockResponse().setResponseCode(409).setBody("""{"error":"SESSION_BUSY"}"""))
            val busy = client.deleteSession("s1").exceptionOrNull() as GatewayApiException
            assertEquals(409, busy.httpCode)
            assertEquals("SESSION_BUSY", busy.errorCode)
        }
    }

    @Test
    fun errorCodeParserToleratesCommonBodyShapes() {
        assertEquals("SESSION_BUSY", GatewayApiException.parseErrorCode("""{"error":"SESSION_BUSY"}"""))
        assertEquals("SESSION_BUSY", GatewayApiException.parseErrorCode("""{"code":"SESSION_BUSY"}"""))
        assertEquals("SESSION_BUSY", GatewayApiException.parseErrorCode("""{"error":{"code":"SESSION_BUSY"}}"""))
        // Human-readable messages are returned verbatim; classification then
        // relies on the HTTP status instead of the code.
        assertEquals("Session not found", GatewayApiException.parseErrorCode("""{"error":"Session not found"}"""))
        assertNull(GatewayApiException.parseErrorCode("""{"error":""}"""))
        assertNull(GatewayApiException.parseErrorCode("not json"))
        assertNull(GatewayApiException.parseErrorCode("{}"))
    }
}