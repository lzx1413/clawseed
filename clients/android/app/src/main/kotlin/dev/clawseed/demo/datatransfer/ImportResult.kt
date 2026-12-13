package dev.clawseed.demo.datatransfer

/** Summary of an import operation. */
data class ImportResult(
    val importedPlugins: Int = 0,
    val skippedPlugins: Int = 0,
    val importedSkills: Int = 0,
    val importedMemories: Int = 0,
    val importedSessions: Int = 0,
    val importedMessages: Int = 0,
    val importedPersonalityFiles: Int = 0,
    val importedProfileItems: Int = 0,
    val skippedProfileItems: Int = 0,
    val importedProfile: Boolean = false,
    val importedConfig: Boolean = false,
    val importedBackupSettings: Boolean = false,
    val importedTasks: Int = 0,
    val importedWorkspaceFiles: Int = 0,
    val skippedWorkspaceFiles: Int = 0,
    val warnings: List<String> = emptyList(),
    val errors: List<String> = emptyList(),
) {
    val isSuccess: Boolean get() = errors.isEmpty()
    // summary is now resolved in Composable context via ImportResultSummary composable
}
