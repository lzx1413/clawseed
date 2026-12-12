package dev.clawseed.sdk.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Wire values for [MediaRef.kind]. Unknown kinds still render as a file card. */
object MediaKinds {
    const val IMAGE = "image"
    const val AUDIO = "audio"
    const val VIDEO = "video"
    const val DOCUMENT = "document"
}

/**
 * Immutable, content-addressed media identity.
 *
 * Bytes are fetched by [mediaId] from the session media endpoint; no server-local
 * path ever reaches the client. [offloaded] marks a workspace snapshot kept in
 * path mode: it may become unavailable and must not be treated as durable bytes.
 */
@Serializable
data class MediaRef(
    @SerialName("media_id") val mediaId: String,
    val kind: String,
    val mime: String,
    val bytes: Long,
    val name: String,
    val sha256: String,
    val width: Int? = null,
    val height: Int? = null,
    @SerialName("duration_ms") val durationMs: Long? = null,
    val offloaded: Boolean = false,
) {
    val isImage: Boolean get() = kind == MediaKinds.IMAGE
    val isAudio: Boolean get() = kind == MediaKinds.AUDIO
    val isVideo: Boolean get() = kind == MediaKinds.VIDEO
    val isDocument: Boolean get() = kind == MediaKinds.DOCUMENT

    /** `wm_*` ids are workspace snapshots served from a different endpoint. */
    val isWorkspaceSnapshot: Boolean get() = mediaId.startsWith("wm_")
}

/** Per-kind upload ceilings advertised in `session_start.media_max_bytes`. */
@Serializable
data class MediaMaxBytes(
    val image: Long,
    val file: Long,
    val video: Long,
) {
    fun limitFor(kind: String): Long = when (kind) {
        MediaKinds.IMAGE -> image
        MediaKinds.AUDIO, MediaKinds.VIDEO -> video
        else -> file
    }
}

/**
 * Client-side mirrors of the gateway media ceilings (`clawseed-config` media
 * defaults). The gateway enforces the advertised per-kind limit at upload time;
 * these only let the composer fail fast before staging bytes locally.
 */
object MediaLimits {
    const val MAX_MESSAGE_MEDIA = 8
    const val MAX_MESSAGE_IMAGES = 4
    const val MAX_MESSAGE_FILES = 4
    const val MAX_FILE_BYTES = 200L * 1024 * 1024
    const val MAX_MESSAGE_BYTES = 400L * 1024 * 1024
}