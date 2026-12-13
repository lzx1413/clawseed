package dev.clawseed.demo.ui.persona

import androidx.annotation.StringRes
import dev.clawseed.demo.R
import dev.clawseed.sdk.core.model.ToolInfo

internal enum class ToolGroup(@param:StringRes val labelRes: Int) {
    FILES(R.string.tools_group_files),
    NETWORK(R.string.tools_group_network),
    MEMORY(R.string.tools_group_memory),
    TASKS(R.string.tools_group_tasks),
    DEVICE(R.string.tools_group_device),
    OTHER(R.string.tools_group_other),
}

internal fun groupToolNames(names: List<String>): Map<ToolGroup, List<String>> = names.distinct().sorted()
    .groupBy { name ->
        when {
            name.startsWith("app__") -> ToolGroup.DEVICE
            name.startsWith("file_") || name in setOf("glob_search", "content_search", "pdf_read", "shell", "linux_exec", "runtime_status", "git_operations") -> ToolGroup.FILES
            name.startsWith("web_") || name == "http_request" -> ToolGroup.NETWORK
            name.startsWith("memory_") || name.startsWith("knowledge") -> ToolGroup.MEMORY
            name.startsWith("cron_") || name.startsWith("alarm_") -> ToolGroup.TASKS
            else -> ToolGroup.OTHER
        }
    }.toSortedMap(compareBy { it.ordinal })

/**
 * Persona selections are persisted by tool name, while the live catalog shrinks
 * when a plugin is uninstalled and can temporarily miss a plugin that failed to
 * start. Counts and lists must describe what is actually available, so names
 * absent from the catalog are dropped and "*" selects every live tool. An empty
 * catalog means the tools could not be loaded: keep the stored selection rather
 * than claiming the persona has no tools at all.
 */
internal fun liveToolNames(names: Collection<String>, tools: List<ToolInfo>): List<String> {
    if (tools.isEmpty()) return names.toList()
    if ("*" in names) return tools.map { it.name }
    val live = tools.mapTo(HashSet()) { it.name }
    return names.filter { it in live }
}
