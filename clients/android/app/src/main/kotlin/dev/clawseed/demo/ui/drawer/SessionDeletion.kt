package dev.clawseed.demo.ui.drawer

import dev.clawseed.sdk.core.client.GatewayApiException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

internal data class SessionDeletionResult(val deleted: Set<String>, val failed: Set<String>)

/** True when the gateway no longer knows the session, so deletion is already done.
 *  Local cleanup should still run to keep the client idempotent. */
internal fun isSessionGone(error: Throwable?): Boolean {
    val api = error as? GatewayApiException ?: return false
    return api.httpCode == 404 || api.errorCode == "SESSION_NOT_FOUND"
}

/** True when the session has an active turn; deletion must be retried later. */
internal fun isSessionBusy(error: Throwable?): Boolean {
    val api = error as? GatewayApiException ?: return false
    return api.httpCode == 409 || api.errorCode == "SESSION_BUSY"
}

/** Delete only the confirmed snapshot; retain failed sessions and report each success immediately. */
internal suspend fun deleteHistorySessions(
    sessionIds: List<String>,
    delete: suspend (String) -> Result<Unit>,
    onDeleted: (String) -> Unit,
): SessionDeletionResult {
    val deleted = mutableSetOf<String>()
    val failed = mutableSetOf<String>()
    for (id in sessionIds.distinct()) {
        currentCoroutineContext().ensureActive()
        val result = try {
            delete(id)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Result.failure(e)
        }
        // Some SDK calls wrap cancellation in Result; never continue a cancelled batch.
        (result.exceptionOrNull() as? CancellationException)?.let { throw it }
        if (result.isSuccess) {
            deleted += id
            onDeleted(id)
        } else {
            failed += id
        }
    }
    return SessionDeletionResult(deleted, failed)
}
