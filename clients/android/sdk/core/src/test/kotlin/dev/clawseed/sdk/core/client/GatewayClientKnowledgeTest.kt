package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.KnowledgeCaptureRequest
import dev.clawseed.sdk.core.model.KnowledgeRelateRequest
import dev.clawseed.sdk.core.model.KnowledgeSearchRequest
import kotlinx.coroutines.test.runTest
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class GatewayClientKnowledgeTest {
    @Test
    fun runsKnowledgeCrudAndStatusCallsWithNamespace() = runTest {
        MockWebServer().use { server ->
            server.start()
            server.enqueue(MockResponse().setBody("""{"id":"entity-1","evidence_id":"evidence-1"}"""))
            server.enqueue(MockResponse().setBody("""{"entities":[]}"""))
            server.enqueue(MockResponse().setBody("""{"id":"relation-1","evidence_id":"evidence-1"}"""))
            server.enqueue(MockResponse().setBody("""{"entities":1,"relations":1}"""))
            server.enqueue(MockResponse().setBody("""{"pending":0,"running":0,"failed":0,"completed":1}"""))

            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")
            val capture = client.captureKnowledge(
                KnowledgeCaptureRequest("op-1", "project", "ClawSeed", "Uses SQLite"),
                namespace = "mobile",
            ).getOrThrow()
            assertEquals("entity-1", capture.id)
            assertEquals("/api/users/me/knowledge?namespace=mobile", server.takeRequest().path)

            client.searchKnowledge(KnowledgeSearchRequest(query = "SQLite"), namespace = "mobile").getOrThrow()
            assertEquals("/api/users/me/knowledge/search?namespace=mobile", server.takeRequest().path)

            client.relateKnowledge(
                KnowledgeRelateRequest("op-2", "entity-1", "uses", "entity-2", "evidence-1"),
                namespace = "mobile",
            ).getOrThrow()
            assertEquals("/api/users/me/knowledge/relate?namespace=mobile", server.takeRequest().path)

            assertEquals(1, client.knowledgeStats(namespace = "mobile").getOrThrow().entities)
            assertEquals("/api/users/me/knowledge/stats?namespace=mobile", server.takeRequest().path)
            assertEquals(1, client.knowledgeOutbox(namespace = "mobile").getOrThrow().completed)
            assertEquals("Bearer token-1", server.takeRequest().getHeader("Authorization"))
            assertTrue(server.requestCount == 5)
        }
    }
}
