package dev.clawseed.sdk.core.client

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/**
 * Non-2xx response from the gateway, carrying the HTTP status and the
 * machine-readable error code when the body provides one.
 *
 * The message keeps the legacy `HTTP <code>: <body>` format so existing
 * callers that surface [message] are unaffected.
 */
class GatewayApiException(
    val httpCode: Int,
    val errorCode: String?,
    message: String,
) : Exception(message) {

    companion object {
        /**
         * Extracts an error code from a gateway error body. Tolerates the
         * common shapes `{"error":"CODE"}`, `{"code":"CODE"}` and
         * `{"error":{"code":"CODE"}}`; returns null for anything else.
         */
        fun parseErrorCode(body: String): String? = runCatching {
            val obj = Json.parseToJsonElement(body).jsonObject
            when (val err = obj["error"]) {
                is JsonPrimitive -> err.contentOrNull
                is JsonObject -> err["code"]?.jsonPrimitive?.contentOrNull
                else -> obj["code"]?.jsonPrimitive?.contentOrNull
            }?.takeIf { it.isNotBlank() }
        }.getOrNull()
    }
}