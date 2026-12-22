package dev.clawseed.demo.ui.navigation

import androidx.compose.runtime.Composable
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.luminance
import dev.clawseed.demo.ui.components.GlassBackdropHost
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.scheduled.ManualTaskRunRequest
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.ui.chat.ChatScreen
import dev.clawseed.demo.ui.persona.PersonaManagerScreen
import dev.clawseed.demo.ui.profile.MemoryManagementScreen
import dev.clawseed.demo.ui.scheduled.ScheduledTasksScreen
import dev.clawseed.demo.ui.settings.AboutScreen
import dev.clawseed.demo.ui.settings.SettingsScreen
import dev.clawseed.demo.ui.settings.SkillManagementScreen
import dev.clawseed.demo.ui.settings.ToolManagementScreen
import dev.clawseed.demo.ui.settings.McpServersScreen
import dev.clawseed.demo.ui.settings.McpServerDetailScreen

object Routes {
    const val CHAT = "chat"
    const val ABOUT = "about"
    const val SETTINGS = "settings"
    const val SCHEDULED_TASKS = "scheduled_tasks"
    const val PERSONAS = "personas"
    const val MEMORY_MANAGEMENT = "user_profile" // Preserve saved navigation stacks across upgrades.
    const val SKILL_MANAGEMENT = "skill_management"
    const val TOOL_MANAGEMENT = "tool_management"
    const val MCP_SERVERS = "mcp_servers"
    const val MCP_SERVER_NAME_ARG = "name"
    const val MCP_SERVER_DETAIL = "mcp_server_detail/{$MCP_SERVER_NAME_ARG}"

    fun mcpServerDetail(name: String): String =
        "mcp_server_detail/${java.net.URLEncoder.encode(name, "UTF-8")}"
    const val PERSONA_NAME_ARG = "name"
    const val PERSONA_DETAIL = "personas/{$PERSONA_NAME_ARG}"

    fun personaDetail(name: String): String =
        "personas/${java.net.URLEncoder.encode(name, "UTF-8")}"
}

@Composable
fun ClawseedNavHost(
    navController: NavHostController,
    onToggleDrawer: () -> Unit,
    showDrawerToggle: Boolean = true,
    onNewSession: (String?) -> Unit = {},
    defaultPersonaName: String? = null,
    currentSessionId: String? = null,
    onSessionIdChanged: (String?) -> Unit = {},
    onSessionEstablished: () -> Unit = {},
    sessionVersion: Int = 0,
    newSessionPersona: String? = null,
    hasNewSessionPersona: Boolean = false,
    onNewSessionPersonaConsumed: () -> Unit = {},
    pendingTaskRun: ManualTaskRunRequest? = null,
    onPendingTaskRunConsumed: () -> Unit = {},
    localStore: LocalStore? = null,
    onRunTask: (ScheduledTask) -> Unit = {},
    onOpenTaskSession: (String) -> Unit = {},
) {
    NavHost(
        navController = navController,
        startDestination = Routes.CHAT,
    ) {
        composable(Routes.CHAT) {
            ChatScreen(
                onToggleDrawer = onToggleDrawer,
                showDrawerToggle = showDrawerToggle,
                onNewSession = onNewSession,
                defaultPersonaName = defaultPersonaName,
                sessionId = currentSessionId,
                onSessionIdChanged = onSessionIdChanged,
                onSessionEstablished = onSessionEstablished,
                sessionVersion = sessionVersion,
                newSessionPersona = newSessionPersona,
                hasNewSessionPersona = hasNewSessionPersona,
                onNewSessionPersonaConsumed = onNewSessionPersonaConsumed,
                pendingTaskRun = pendingTaskRun,
                onPendingTaskRunConsumed = onPendingTaskRunConsumed,
                onOpenPersona = { persona -> navController.navigate(Routes.personaDetail(persona)) },
            )
        }
        composable(Routes.ABOUT) {
            AppPageBackdrop { AboutScreen(onBack = { navController.popBackStack() }) }
        }
        composable(Routes.SETTINGS) {
            AppPageBackdrop { SettingsScreen(
                onBack = { navController.popBackStack() },
                onManageSkills = { navController.navigate(Routes.SKILL_MANAGEMENT) },
                onManageTools = { navController.navigate(Routes.TOOL_MANAGEMENT) },
                onManageMcp = { navController.navigate(Routes.MCP_SERVERS) },
                localStore = localStore,
            ) }
        }
        composable(Routes.SKILL_MANAGEMENT) {
            AppPageBackdrop { SkillManagementScreen(onBack = { navController.popBackStack() }) }
        }
        composable(Routes.TOOL_MANAGEMENT) {
            AppPageBackdrop { ToolManagementScreen(onBack = { navController.popBackStack() }) }
        }
        composable(Routes.MCP_SERVERS) {
            AppPageBackdrop {
                McpServersScreen(
                    onBack = { navController.popBackStack() },
                    onOpenDetail = { name -> navController.navigate(Routes.mcpServerDetail(name)) },
                )
            }
        }
        composable(Routes.MCP_SERVER_DETAIL) { backStackEntry ->
            val encoded = backStackEntry.arguments?.getString(Routes.MCP_SERVER_NAME_ARG).orEmpty()
            val name = java.net.URLDecoder.decode(encoded, "UTF-8")
            AppPageBackdrop {
                McpServerDetailScreen(
                    serverName = name,
                    onBack = { navController.popBackStack() },
                )
            }
        }
        composable(Routes.MEMORY_MANAGEMENT) {
            AppPageBackdrop { MemoryManagementScreen(onBack = { navController.popBackStack() }) }
        }
        composable(Routes.SCHEDULED_TASKS) {
            AppPageBackdrop { ScheduledTasksScreen(
                onBack = { navController.popBackStack() },
                onRunTask = onRunTask,
                onSettings = { navController.navigate(Routes.SETTINGS) },
                onOpenSession = onOpenTaskSession,
            ) }
        }
        composable(Routes.PERSONAS) {
            AppPageBackdrop { PersonaManagerScreen(
                onBack = { navController.popBackStack() },
                onStartChat = { persona ->
                    onNewSession(persona)
                },
            ) }
        }
        composable(Routes.PERSONA_DETAIL) { backStackEntry ->
            val encoded = backStackEntry.arguments?.getString(Routes.PERSONA_NAME_ARG).orEmpty()
            AppPageBackdrop { PersonaManagerScreen(
                onBack = { navController.popBackStack() },
                onStartChat = { persona ->
                    onNewSession(persona)
                },
                initialPersona = java.net.URLDecoder.decode(encoded, "UTF-8"),
            ) }
        }
    }
}

@Composable
private fun AppPageBackdrop(content: @Composable () -> Unit) {
    val colors = MaterialTheme.colorScheme
    // Light keeps only a faint glow so glass cards composite to neutral white;
    // dark keeps the stronger tint it has always had.
    val glow = if (colors.surface.luminance() > 0.5f) 0.10f else 0.45f
    GlassBackdropHost(
        modifier = Modifier.fillMaxSize(),
        background = {
            androidx.compose.foundation.layout.Box(
                Modifier.fillMaxSize().background(colors.background).background(Brush.verticalGradient(listOf(
                    colors.background, colors.primaryContainer.copy(alpha = glow), colors.background,
                )))
            )
        },
        content = { content() },
    )
}
