package dev.clawseed.sdk.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** A directory registered as a workspace on the gateway. */
@Serializable
data class WorkspaceInfo(
    val id: String,
    val path: String,
    val title: String = "",
    @SerialName("created_at") val createdAt: String = "",
    @SerialName("updated_at") val updatedAt: String = "",
)

/** One browsable subdirectory returned by GET /api/directories. */
@Serializable
data class DirectoryEntry(
    val name: String,
    val path: String,
)

/** Result of browsing a directory on the gateway host. */
@Serializable
data class DirectoryListing(
    val path: String,
    val directories: List<DirectoryEntry> = emptyList(),
)