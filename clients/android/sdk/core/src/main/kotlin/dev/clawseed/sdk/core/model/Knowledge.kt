package dev.clawseed.sdk.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class KnowledgeCaptureRequest(
    @SerialName("operation_id") val operationId: String,
    @SerialName("node_type") val nodeType: String,
    val title: String,
    val content: String,
)

@Serializable
data class KnowledgeRelateRequest(
    @SerialName("operation_id") val operationId: String,
    @SerialName("from_id") val fromId: String,
    val relation: String,
    @SerialName("to_id") val toId: String,
    @SerialName("evidence_id") val evidenceId: String,
    @SerialName("valid_from") val validFrom: String? = null,
    @SerialName("valid_to") val validTo: String? = null,
)

@Serializable
data class KnowledgeMutationResult(
    val id: String,
    @SerialName("evidence_id") val evidenceId: String,
)

@Serializable
data class KnowledgeSearchRequest(
    val query: String = "",
    @SerialName("entity_id") val entityId: String? = null,
    val limit: Int? = null,
    val offset: Int = 0,
)

@Serializable
data class KnowledgeEvidence(
    val id: String,
    val excerpt: String,
    @SerialName("observed_at") val observedAt: String,
)

@Serializable
data class KnowledgeEntity(
    val id: String,
    val namespace: String,
    @SerialName("node_type") val nodeType: String,
    val title: String,
    val evidence: KnowledgeEvidence,
)

@Serializable
data class KnowledgeEntities(val entities: List<KnowledgeEntity> = emptyList())

@Serializable
data class KnowledgeRelation(
    val id: String,
    @SerialName("from_id") val fromId: String,
    val relation: String,
    @SerialName("to_id") val toId: String,
    @SerialName("evidence_ids") val evidenceIds: List<String> = emptyList(),
    @SerialName("valid_from") val validFrom: String? = null,
    @SerialName("valid_to") val validTo: String? = null,
)

@Serializable
data class KnowledgeRelations(val relations: List<KnowledgeRelation> = emptyList())

@Serializable
data class KnowledgeStats(val entities: Long = 0, val relations: Long = 0)

@Serializable
data class KnowledgeOutboxStats(
    val pending: Long = 0,
    val running: Long = 0,
    val failed: Long = 0,
    val completed: Long = 0,
)
