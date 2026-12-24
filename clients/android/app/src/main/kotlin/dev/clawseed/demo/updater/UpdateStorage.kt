package dev.clawseed.demo.updater

import dev.clawseed.demo.data.LocalStore
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/** Persist the full available-update payload so the About screen can restore
 *  download and install state without another network check. */
internal object UpdateStorage {
    private val json = Json { ignoreUnknownKeys = true }

    fun encode(info: UpdateInfo?): String? =
        info?.let { json.encodeToString(it) }

    fun decode(raw: String?): UpdateInfo? {
        val value = raw?.takeIf { it.isNotBlank() } ?: return null
        return runCatching { json.decodeFromString<UpdateInfo>(value) }.getOrNull()
    }

    suspend fun persist(store: LocalStore, info: UpdateInfo?) {
        store.setAvailableUpdate(info?.versionName, encode(info))
    }
}
