package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.McpServerInput
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class McpClientApiTest {
    private val serverJson = """
        {
          "name":"docs","enabled":true,"transport":"streamable-http",
          "command":null,"args":[],"cwd":null,"url":"https://example.com/mcp",
          "env_configured":false,"headers_configured":true,
          "configured_env":[],"configured_headers":["Authorization"],
          "tool_call_timeout_ms":60000,"fail_on_startup_error":false,
          "status":"connected","tool_count":2,
          "supports_resources":true,"supports_prompts":false,"last_error":null,
          "tool_filters":["!write"], 
          "tools":[
            {"name":"mcp__docs__search","description":"Search docs","enabled":true},
            {"name":"mcp__docs__write","description":"Write docs","enabled":false}
          ]
        }
    """.trimIndent()

    @Test
    fun listsAndMutatesMcpServers() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")

            server.enqueue(MockResponse().setBody("""{"enabled":true,"deferred_loading":false,"servers":[$serverJson]}"""))
            val list = client.mcpServers().getOrThrow()
            assertTrue(list.enabled)
            assertEquals(1, list.servers.size)
            assertEquals("streamable-http", list.servers[0].transport)
            assertEquals(2, list.servers[0].toolCount)
            assertEquals(listOf("Authorization"), list.servers[0].configuredHeaders)
            assertFalse(list.servers[0].envConfigured)
            assertTrue(list.servers[0].supportsResources)
            assertFalse(list.servers[0].supportsPrompts)
            assertEquals(listOf("!write"), list.servers[0].toolFilters)
            assertEquals(2, list.servers[0].tools.size)
            assertFalse(list.servers[0].tools[1].enabled)
            val listRequest = server.takeRequest()
            assertEquals("/api/mcp/servers", listRequest.path)
            assertEquals("Bearer token-1", listRequest.getHeader("Authorization"))

            server.enqueue(MockResponse().setResponseCode(201).setBody("""{"status":"ok","server":$serverJson}"""))
            val created = client.createMcpServer(
                McpServerInput(
                    name = "docs",
                    transport = "streamable-http",
                    url = "https://example.com/mcp",
                    headers = mapOf("Authorization" to "Bearer secret"),
                ),
            ).getOrThrow()
            assertEquals("docs", created.name)
            val createRequest = server.takeRequest()
            assertEquals("POST", createRequest.method)
            assertEquals("/api/mcp/servers", createRequest.path)
            val payload = Json.parseToJsonElement(createRequest.body.readUtf8()).jsonObject
            assertEquals("docs", payload["name"]?.toString()?.trim('"'))
            assertFalse(payload.containsKey("env"), "null fields should be omitted: $payload")

            server.enqueue(MockResponse().setBody("""{"status":"ok","server":$serverJson}"""))
            client.updateMcpServer("docs", McpServerInput(enabled = false)).getOrThrow()
            val updateRequest = server.takeRequest()
            assertEquals("PUT", updateRequest.method)
            assertEquals("/api/mcp/servers/docs", updateRequest.path)
            val updatePayload = Json.parseToJsonElement(updateRequest.body.readUtf8()).jsonObject
            assertEquals("false", updatePayload["enabled"]?.toString())
            assertFalse(updatePayload.containsKey("headers"), "omitted headers keep stored values")

            server.enqueue(MockResponse().setBody("""{"status":"ok","server":$serverJson}"""))
            client.toggleMcpTool("docs", "mcp__docs__write", false).getOrThrow()
            val toggleRequest = server.takeRequest()
            assertEquals("PATCH", toggleRequest.method)
            assertEquals("/api/mcp/servers/docs/tools", toggleRequest.path)
            val togglePayload = Json.parseToJsonElement(toggleRequest.body.readUtf8()).jsonObject
            assertEquals("mcp__docs__write", togglePayload["tool"]?.toString()?.trim('"'))
            assertEquals("false", togglePayload["enabled"]?.toString())

            server.enqueue(MockResponse().setBody("""{"status":"ok","server":$serverJson}"""))
            client.setMcpToolFilters("docs", listOf("search_*")).getOrThrow()
            val filtersRequest = server.takeRequest()
            assertEquals("PUT", filtersRequest.method)
            assertEquals("/api/mcp/servers/docs/tool-filters", filtersRequest.path)
            val filtersPayload = Json.parseToJsonElement(filtersRequest.body.readUtf8()).jsonObject
            assertEquals("search_*", filtersPayload["filters"]?.toString()?.trim('[', ']', '"'))

            server.enqueue(MockResponse().setBody("""{"status":"ok","server":$serverJson}"""))
            client.reconnectMcpServer("docs").getOrThrow()
            val reconnectRequest = server.takeRequest()
            assertEquals("POST", reconnectRequest.method)
            assertEquals("/api/mcp/servers/docs/reconnect", reconnectRequest.path)

            server.enqueue(MockResponse().setBody("""{"status":"ok","name":"docs"}"""))
            client.deleteMcpServer("docs").getOrThrow()
            val deleteRequest = server.takeRequest()
            assertEquals("DELETE", deleteRequest.method)
            assertEquals("/api/mcp/servers/docs", deleteRequest.path)
        }
    }
    @Test
    fun browsesMcpResourcesAndPrompts() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = GatewayClient(server.url("").toString().trimEnd('/'), "token-1")

            server.enqueue(MockResponse().setBody("""
                {"resources":[{"uri":"file:///doc.txt","name":"doc","description":"A doc","mimeType":"text/plain"}],
                 "resource_templates":[{"uriTemplate":"file:///{path}","name":"file","mimeType":"text/plain"}]}
            """.trimIndent()))
            val resources = client.mcpResources("docs").getOrThrow()
            assertEquals("file:///doc.txt", resources.resources.single().uri)
            assertEquals("file:///{path}", resources.resourceTemplates.single().uriTemplate)
            assertEquals("/api/mcp/servers/docs/resources", server.takeRequest().path)

            server.enqueue(MockResponse().setBody("""
                {"contents":[
                  {"uri":"file:///doc.txt","mime_type":"text/plain","text":"resource body","truncated":false},
                  {"uri":"file:///img.png","mime_type":"image/png","blob_bytes":12,"truncated":false}
                ]}
            """.trimIndent()))
            val read = client.readMcpResource("docs", "file:///doc.txt").getOrThrow()
            assertEquals("resource body", read.contents[0].text)
            assertEquals(12L, read.contents[1].blobBytes)
            val readRequest = server.takeRequest()
            assertEquals("POST", readRequest.method)
            assertEquals("/api/mcp/servers/docs/resources/read", readRequest.path)
            val readPayload = Json.parseToJsonElement(readRequest.body.readUtf8()).jsonObject
            assertEquals("file:///doc.txt", readPayload["uri"]?.toString()?.trim('"'))

            server.enqueue(MockResponse().setBody("""
                {"prompts":[{"name":"greet","description":"Greeting","arguments":[
                  {"name":"who","description":"Name","required":true}
                ]}]}
            """.trimIndent()))
            val prompts = client.mcpPrompts("docs").getOrThrow()
            assertEquals("greet", prompts.prompts.single().name)
            assertTrue(prompts.prompts.single().arguments.single().required)
            assertEquals("/api/mcp/servers/docs/prompts", server.takeRequest().path)

            server.enqueue(MockResponse().setBody("""
                {"description":"Greeting","messages":[{"role":"user","text":"hello Ada","truncated":false}]}
            """.trimIndent()))
            val prompt = client.getMcpPrompt("docs", "greet", mapOf("who" to "Ada")).getOrThrow()
            assertEquals("hello Ada", prompt.messages.single().text)
            val promptRequest = server.takeRequest()
            assertEquals("POST", promptRequest.method)
            assertEquals("/api/mcp/servers/docs/prompts/get", promptRequest.path)
            val promptPayload = Json.parseToJsonElement(promptRequest.body.readUtf8()).jsonObject
            assertEquals("greet", promptPayload["name"]?.toString()?.trim('"'))
            assertEquals("Ada", promptPayload["arguments"]?.let { Json.parseToJsonElement(it.toString()).jsonObject["who"]?.toString()?.trim('"') })
        }
    }

}
