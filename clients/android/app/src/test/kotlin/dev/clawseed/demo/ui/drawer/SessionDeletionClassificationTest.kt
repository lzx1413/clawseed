package dev.clawseed.demo.ui.drawer

import dev.clawseed.sdk.core.client.GatewayApiException
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionDeletionClassificationTest {

    @Test
    fun notFoundStatusOrCodeMeansSessionAlreadyGone() {
        assertTrue(isSessionGone(GatewayApiException(404, "SESSION_NOT_FOUND", "HTTP 404: gone")))
        assertTrue(isSessionGone(GatewayApiException(404, null, "HTTP 404: Session not found")))
        assertTrue(isSessionGone(GatewayApiException(400, "SESSION_NOT_FOUND", "HTTP 400: gone")))
        assertFalse(isSessionGone(GatewayApiException(409, "SESSION_BUSY", "HTTP 409: busy")))
        assertFalse(isSessionGone(IllegalStateException("HTTP 404: legacy plain exception")))
        assertFalse(isSessionGone(null))
    }

    @Test
    fun conflictStatusOrCodeMeansSessionBusy() {
        assertTrue(isSessionBusy(GatewayApiException(409, "SESSION_BUSY", "HTTP 409: busy")))
        assertTrue(isSessionBusy(GatewayApiException(409, null, "HTTP 409: busy")))
        assertTrue(isSessionBusy(GatewayApiException(400, "SESSION_BUSY", "HTTP 400: busy")))
        assertFalse(isSessionBusy(GatewayApiException(404, "SESSION_NOT_FOUND", "HTTP 404: gone")))
        assertFalse(isSessionBusy(IllegalStateException("HTTP 409: legacy plain exception")))
        assertFalse(isSessionBusy(null))
    }
}