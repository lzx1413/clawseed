package dev.clawseed.demo.ui.chat

import dev.clawseed.sdk.core.client.GatewayApiException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class TtsRetryTest {

    @Test
    fun classifiesRetryableAndPermanentErrors() {
        assertTrue(isRetryableTtsError(IOException("timeout")))
        assertTrue(isRetryableTtsError(IllegalStateException("TTS response is empty")))
        assertTrue(isRetryableTtsError(InvalidTtsAudioException(IllegalArgumentException("bad wav"))))
        assertTrue(isRetryableTtsError(GatewayApiException(408, null, "HTTP 408")))
        assertTrue(isRetryableTtsError(GatewayApiException(429, null, "HTTP 429")))
        assertTrue(isRetryableTtsError(GatewayApiException(502, null, "HTTP 502")))
        assertFalse(isRetryableTtsError(GatewayApiException(400, null, "HTTP 400")))
        assertFalse(isRetryableTtsError(GatewayApiException(412, null, "HTTP 412")))
        assertFalse(isRetryableTtsError(IllegalArgumentException("TTS text must not be blank")))
        assertFalse(isRetryableTtsError(CancellationException("cancelled")))
    }

    @Test
    fun retriesTransientFailureWithBackoffThenSucceeds() = runTest {
        var calls = 0
        val delays = mutableListOf<Long>()
        val result = retryTtsAttempts<String>(
            maxAttempts = 3,
            initialDelayMs = 400L,
            isRetryable = ::isRetryableTtsError,
            onRetry = { _, _, delayMs -> delays += delayMs },
        ) {
            calls++
            if (calls < 3) Result.failure(IOException("transient")) else Result.success("ok")
        }
        assertEquals("ok", result.getOrThrow())
        assertEquals(3, calls)
        assertEquals(listOf(400L, 800L), delays)
    }

    @Test
    fun returnsFailureAfterExhaustingAttempts() = runTest {
        var calls = 0
        val result = retryTtsAttempts<String>(
            maxAttempts = 3,
            initialDelayMs = 400L,
            isRetryable = ::isRetryableTtsError,
        ) {
            calls++
            Result.failure(IOException("still down"))
        }
        assertTrue(result.isFailure)
        assertEquals(3, calls)
    }

    @Test
    fun doesNotRetryPermanentGatewayError() = runTest {
        var calls = 0
        val delays = mutableListOf<Long>()
        val result = retryTtsAttempts<String>(
            maxAttempts = 3,
            initialDelayMs = 400L,
            isRetryable = ::isRetryableTtsError,
            onRetry = { _, _, delayMs -> delays += delayMs },
        ) {
            calls++
            Result.failure(GatewayApiException(400, null, "HTTP 400: bad request"))
        }
        assertTrue(result.isFailure)
        assertEquals(1, calls)
        assertTrue(delays.isEmpty())
    }
}
