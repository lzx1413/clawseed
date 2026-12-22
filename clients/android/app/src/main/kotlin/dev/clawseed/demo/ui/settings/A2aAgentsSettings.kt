package dev.clawseed.demo.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.A2aAgentCreateRequest
import dev.clawseed.sdk.core.model.A2aAgentEntry
import dev.clawseed.sdk.core.model.A2aAgentUpdateRequest
import dev.clawseed.sdk.core.model.A2aAuthProfile
import dev.clawseed.sdk.core.model.A2aTaskRecord
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private data class A2aAgentsUiState(
    val loading: Boolean = true,
    val busy: Boolean = false,
    val enabled: Boolean = false,
    val agents: List<A2aAgentEntry> = emptyList(),
    val authProfiles: List<A2aAuthProfile> = emptyList(),
    val tasks: List<A2aTaskRecord> = emptyList(),
    val error: String? = null,
    val message: String? = null,
)

private val TRUST_VALUES = listOf("personal", "organization", "public")

@Composable
internal fun A2aAgentsSettingsPage() {
    val scope = rememberCoroutineScope()
    val client = remember {
        if (ClawSeedAndroid.isInitialized) ClawSeedAndroid.gatewayClient() else null
    }
    var state by remember { mutableStateOf(A2aAgentsUiState()) }
    var agentUrl by remember { mutableStateOf("") }
    var agentName by remember { mutableStateOf("") }
    var trustIndex by remember { mutableIntStateOf(0) }
    var deleteTarget by remember { mutableStateOf<A2aAgentEntry?>(null) }
    var inputDrafts by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    val trustLabels = listOf(
        stringResource(R.string.a2a_trust_personal),
        stringResource(R.string.a2a_trust_organization),
        stringResource(R.string.a2a_trust_public),
    )

    fun reload(showLoading: Boolean = true) {
        scope.launch {
            if (showLoading) state = state.copy(loading = true, error = null)
            val gateway = client
            if (gateway == null) {
                state = state.copy(loading = false, error = "gateway unavailable")
                return@launch
            }
            gateway.a2aAgents().fold(
                onSuccess = { result ->
                    state = state.copy(
                        loading = false,
                        enabled = result.enabled,
                        agents = result.agents,
                        authProfiles = result.authProfiles,
                        error = null,
                    )
                },
                onFailure = { error ->
                    state = state.copy(loading = false, error = error.message)
                },
            )
        }
    }

    fun addAgent() {
        val gateway = client ?: return
        val url = agentUrl.trim()
        if (url.isEmpty()) return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.addA2aAgent(
                A2aAgentCreateRequest(
                    agentCardUrl = url,
                    name = agentName.trim().ifEmpty { null },
                    trustLevel = TRUST_VALUES[trustIndex],
                ),
            ).fold(
                onSuccess = {
                    state = state.copy(busy = false, message = null)
                    agentUrl = ""
                    agentName = ""
                    reload(showLoading = false)
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun toggleSkill(agent: A2aAgentEntry, skillId: String) {
        val gateway = client ?: return
        val cardSkillIds = agent.card?.skills?.map { it.id }.orEmpty()
        if (cardSkillIds.isEmpty()) return
        val current = if (agent.allowedSkills.contains("*")) {
            cardSkillIds
        } else {
            agent.allowedSkills.filter { it in cardSkillIds }
        }
        val next = if (current.contains(skillId)) {
            current.filterNot { it == skillId }
        } else {
            current + skillId
        }
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.updateA2aAgent(
                agent.id,
                A2aAgentUpdateRequest(allowedSkills = next),
            ).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reload(showLoading = false)
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun refreshAgent(agent: A2aAgentEntry) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.refreshA2aAgent(agent.id).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reload(showLoading = false)
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun deleteAgent(agent: A2aAgentEntry) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.deleteA2aAgent(agent.id).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reload(showLoading = false)
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun reloadTasks() {
        val gateway = client ?: return
        scope.launch {
            gateway.a2aTasks().onSuccess { result ->
                state = state.copy(tasks = result.tasks)
            }
        }
    }

    fun deleteTask(task: A2aTaskRecord) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.deleteA2aTask(task.taskId).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reloadTasks()
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun cancelTask(task: A2aTaskRecord) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.cancelA2aTask(task.taskId).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reloadTasks()
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun approveTask(task: A2aTaskRecord) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.approveA2aTask(task.taskId, task.approval?.nonce).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reloadTasks()
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun rejectTask(task: A2aTaskRecord) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.rejectA2aTask(task.taskId, nonce = task.approval?.nonce).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    reloadTasks()
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    fun continueTask(task: A2aTaskRecord, message: String, authRetry: Boolean) {
        val gateway = client ?: return
        scope.launch {
            state = state.copy(busy = true, error = null, message = null)
            gateway.continueA2aTask(task.taskId, message, authRetry).fold(
                onSuccess = {
                    state = state.copy(busy = false)
                    inputDrafts = inputDrafts - task.taskId
                    reloadTasks()
                },
                onFailure = { error ->
                    state = state.copy(busy = false, error = error.message)
                },
            )
        }
    }

    LaunchedEffect(Unit) { reload() }
    LaunchedEffect(client) {
        while (isActive) {
            reloadTasks()
            delay(2_000)
        }
    }

    deleteTarget?.let { target ->
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text(stringResource(R.string.a2a_delete_title)) },
            text = { Text(stringResource(R.string.a2a_delete_message)) },
            confirmButton = {
                TextButton(onClick = {
                    deleteTarget = null
                    deleteAgent(target)
                }) { Text(stringResource(R.string.a2a_delete)) }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (state.loading) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp))
                Text(stringResource(R.string.a2a_loading))
            }
        }
        state.error?.let {
            Text(
                stringResource(R.string.a2a_request_failed, it),
                color = MaterialTheme.colorScheme.error,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        state.message?.let {
            Text(it, color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.bodySmall)
        }
        Text(stringResource(R.string.a2a_tasks), style = MaterialTheme.typography.titleMedium)
        if (state.tasks.isEmpty()) {
            Text(
                stringResource(R.string.a2a_tasks_empty),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        state.tasks.take(12).forEach { task ->
            val terminal = taskIsTerminal(task.state)
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                "${task.agentId} · ${task.skill}",
                                style = MaterialTheme.typography.titleSmall,
                            )
                            Text(
                                task.state.replace('_', ' ') +
                                    (task.remoteTaskId?.let { " · $it" } ?: ""),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (!terminal) {
                            TextButton(
                                onClick = { cancelTask(task) },
                                enabled = !state.busy,
                            ) {
                                Text(stringResource(R.string.a2a_task_cancel))
                            }
                        } else {
                            TextButton(
                                onClick = { deleteTask(task) },
                                enabled = !state.busy,
                            ) {
                                Text(stringResource(R.string.a2a_delete))
                            }
                        }
                    }
                    task.progress?.takeIf { it.isNotBlank() }?.let { progress ->
                        Text(
                            stringResource(R.string.a2a_task_progress, progress),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                    if (task.state == "needs_approval") {
                        task.approval?.actionSummary?.takeIf { it.isNotBlank() }?.let { summary ->
                            Text(
                                stringResource(R.string.a2a_task_approval_summary, summary),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(
                                onClick = { approveTask(task) },
                                enabled = !state.busy,
                            ) {
                                Text(stringResource(R.string.a2a_task_approve))
                            }
                            OutlinedButton(
                                onClick = { rejectTask(task) },
                                enabled = !state.busy,
                            ) {
                                Text(stringResource(R.string.a2a_task_reject))
                            }
                        }
                    }
                    if (task.state == "waiting_input" || task.state == "needs_auth") {
                        val prompt = remotePrompt(task)
                        if (prompt.isNotBlank()) {
                            Text(
                                stringResource(R.string.a2a_task_remote_prompt),
                                style = MaterialTheme.typography.labelMedium,
                            )
                            Text(
                                prompt,
                                style = MaterialTheme.typography.bodySmall,
                                maxLines = 4,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (task.state == "waiting_input") {
                            val draft = inputDrafts[task.taskId].orEmpty()
                            OutlinedTextField(
                                value = draft,
                                onValueChange = {
                                    inputDrafts = inputDrafts + (task.taskId to it)
                                },
                                label = { Text(stringResource(R.string.a2a_task_input_hint)) },
                                modifier = Modifier.fillMaxWidth(),
                                enabled = !state.busy,
                            )
                            Button(
                                onClick = { continueTask(task, draft, false) },
                                enabled = !state.busy && draft.isNotBlank(),
                            ) {
                                Text(stringResource(R.string.a2a_task_continue))
                            }
                        } else {
                            Button(
                                onClick = { continueTask(task, "", true) },
                                enabled = !state.busy,
                            ) {
                                Text(stringResource(R.string.a2a_task_retry_auth))
                            }
                        }
                    }
                    task.resultText?.takeIf { it.isNotBlank() }?.let { result ->
                        Text(
                            stringResource(R.string.a2a_task_result),
                            style = MaterialTheme.typography.labelMedium,
                        )
                        Text(
                            result,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 4,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    task.lastError?.takeIf { it.isNotBlank() }?.let { error ->
                        Text(
                            stringResource(R.string.a2a_task_last_error, error),
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
        }
        Text(
            stringResource(R.string.settings_a2a_agents_desc, state.agents.size),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (!state.loading && state.agents.isEmpty()) {
            Text(stringResource(R.string.a2a_no_agents))
        }

        state.agents.forEach { agent ->
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                agent.name.ifBlank { agent.id },
                                style = MaterialTheme.typography.titleMedium,
                            )
                            Text(
                                "${agent.id} · ${agent.agentCardUrl}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                TRUST_VALUES.indexOf(agent.trustLevel).let { index ->
                                    if (index in trustLabels.indices) trustLabels[index] else agent.trustLevel
                                },
                                style = MaterialTheme.typography.labelSmall,
                            )
                        }
                        IconButton(
                            onClick = { refreshAgent(agent) },
                            enabled = !state.busy,
                        ) {
                            Icon(Icons.Default.Refresh, contentDescription = stringResource(R.string.a2a_refresh))
                        }
                        IconButton(
                            onClick = { deleteTarget = agent },
                            enabled = !state.busy,
                        ) {
                            Icon(Icons.Default.Delete, contentDescription = stringResource(R.string.a2a_delete))
                        }
                    }
                    val card = agent.card
                    if (card != null) {
                        Text(
                            "${card.name} · ${stringResource(R.string.a2a_card_version, card.version)}",
                            style = MaterialTheme.typography.bodyMedium,
                        )
                        if (card.description.isNotBlank()) {
                            Text(
                                card.description,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    } else {
                        Text(
                            stringResource(R.string.a2a_card_unavailable),
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    agent.lastError?.let { error ->
                        Text(
                            stringResource(
                                R.string.a2a_request_failed,
                                "${error.category}: ${error.message}",
                            ),
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Text(
                        stringResource(
                            R.string.a2a_allowed_skills,
                            if (agent.allowedSkills.isEmpty()) "—" else agent.allowedSkills.joinToString(", "),
                        ),
                        style = MaterialTheme.typography.bodySmall,
                    )
                    val skills = card?.skills.orEmpty()
                    if (skills.isNotEmpty()) {
                        Text(stringResource(R.string.a2a_skills), style = MaterialTheme.typography.titleSmall)
                        skills.forEach { skill ->
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Checkbox(
                                    checked = agent.allowedSkills.contains("*") ||
                                        agent.allowedSkills.contains(skill.id),
                                    onCheckedChange = { toggleSkill(agent, skill.id) },
                                    enabled = !state.busy,
                                )
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        skill.name.ifBlank { skill.id },
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                    if (skill.description.isNotBlank()) {
                                        Text(
                                            skill.description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            }
                        }
                    } else {
                        Text(
                            stringResource(R.string.a2a_no_skills),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }

        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(stringResource(R.string.a2a_add_agent), style = MaterialTheme.typography.titleMedium)
                OutlinedTextField(
                    value = agentUrl,
                    onValueChange = { agentUrl = it },
                    label = { Text(stringResource(R.string.a2a_agent_card_url)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = agentName,
                    onValueChange = { agentName = it },
                    label = { Text(stringResource(R.string.a2a_agent_name)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(stringResource(R.string.a2a_trust_level), style = MaterialTheme.typography.labelMedium)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    trustLabels.forEachIndexed { index, label ->
                        if (index == trustIndex) {
                            Button(onClick = { trustIndex = index }) { Text(label) }
                        } else {
                            OutlinedButton(onClick = { trustIndex = index }) { Text(label) }
                        }
                    }
                }
                Button(
                    onClick = { addAgent() },
                    enabled = !state.busy && agentUrl.isNotBlank(),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    if (state.busy) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            color = MaterialTheme.colorScheme.onPrimary,
                        )
                    } else {
                        Text(stringResource(R.string.a2a_add_agent))
                    }
                }
            }
        }
    }
}

private fun taskIsTerminal(state: String): Boolean =
    state in setOf("completed", "failed", "canceled", "rejected", "expired")

private fun remotePrompt(task: A2aTaskRecord): String =
    task.remoteTask?.status?.message?.parts
        ?.mapNotNull { it.text }
        ?.joinToString("\n")
        .orEmpty()
        .ifBlank { task.resultText.orEmpty() }
