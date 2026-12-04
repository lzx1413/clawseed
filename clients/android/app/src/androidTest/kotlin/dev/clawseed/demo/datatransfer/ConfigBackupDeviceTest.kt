package dev.clawseed.demo.datatransfer

import androidx.test.platform.app.InstrumentationRegistry
import dev.clawseed.sdk.embedded.GatewayConfigManager
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

class ConfigBackupDeviceTest {
    @Test
    fun configRoundTripPreservesApiKeys() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        assumeTrue(context.packageName.endsWith(".uitest"))
        val config = GatewayConfigManager(context).ensureConfig()
        val original = config.readBytes()
        val fixture = "api_key = \"test-only-key\"\r\n[reliability]\r\napi_keys = [\"test-fallback\"]\r\n".toByteArray()
        try {
            config.writeBytes(fixture)
            val manager = DataTransferManager(context)
            val categories = setOf(DataCategory.CONFIG)
            val archive = ByteArrayOutputStream()
            manager.exportData(categories, archive).getOrThrow()
            config.writeText("")
            val result = manager.importData(archive.toByteArray().inputStream(), categories, emptyMap()).getOrThrow()
            assertTrue(result.errors.toString(), result.importedConfig)
            assertArrayEquals(fixture, config.readBytes())
        } finally {
            config.writeBytes(original)
        }
    }
}
