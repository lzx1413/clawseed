package dev.clawseed.demo.ui.settings

import android.app.Activity
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import kotlinx.coroutines.launch

@Composable
internal fun GroupCard(title: Int, content: @Composable ColumnScope.() -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(stringResource(title), Modifier.padding(start = 8.dp, top = 6.dp),
            style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        SettingsGroup(Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp), content = content)
        }
    }
}

@Composable
private fun GroupIcon(icon: ImageVector, tint: Color) {
    Box(Modifier.size(32.dp).background(tint.copy(alpha = 0.13f), CircleShape), contentAlignment = Alignment.Center) {
        Icon(icon, null, Modifier.size(18.dp), tint = tint)
    }
}

@Composable
private fun Entry(title: Int, icon: ImageVector, tint: Color, value: String? = null, onClick: () -> Unit) {
    BoxWithConstraints {
        val valueWidth = maxWidth * 0.40f
        SettingsRow(
            title = stringResource(title), icon = { GroupIcon(icon, tint) }, onClick = onClick,
            trailing = {
                if (!value.isNullOrBlank()) {
                    Text(value, Modifier.widthIn(max = valueWidth), maxLines = 2, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(18.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant)
            },
        )
    }
}

@Composable
internal fun SettingsModelSummary(state: SettingsUiState, onOpen: (Int) -> Unit) {
    val status = state.status
    val tint = MaterialTheme.colorScheme.primary
    SettingsGroup(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
            SettingsRow(
                title = status?.model?.takeIf { it.isNotBlank() } ?: state.selectedModel.ifBlank {
                    stringResource(R.string.settings_not_configured)
                },
                subtitle = status?.provider ?: stringResource(PROVIDER_PRESETS[state.selectedPresetIndex].displayNameRes),
                icon = { GroupIcon(Icons.Default.Star, tint) },
                onClick = { onOpen(R.string.settings_llm_config) },
            )
            HorizontalDivider(Modifier.padding(start = 44.dp), color = MaterialTheme.colorScheme.outlineVariant)
            val gatewayState = when {
                status != null -> R.string.settings_gateway_connected
                state.downloadProgress?.isComplete == false -> R.string.settings_gateway_starting_download
                else -> R.string.settings_gateway_unreachable
            }
            Entry(R.string.settings_gateway_status, Icons.Default.Info, tint, stringResource(gatewayState)) {
                onOpen(R.string.settings_gateway_status)
            }
        }
    }
}

@Composable
internal fun ModelAndChatGroup(state: SettingsUiState, onOpen: (Int) -> Unit) {
    val tint = MaterialTheme.colorScheme.primary
    val days = ttlHoursToDays(state.sessionTtlHours).toIntOrNull() ?: 0
    val ttl = if (days == 0) stringResource(R.string.settings_session_ttl_never_delete)
        else stringResource(R.string.settings_session_ttl_days, days)
    val threshold = state.contextCompactionThresholdPercent.toIntOrNull() ?: 80
    val trigger = (state.contextWindowTokens.toLongOrNull() ?: 0L) * threshold / 100
    GroupCard(R.string.settings_group_chat) {
        Entry(R.string.settings_session_title, Icons.Default.DateRange, tint, ttl) { onOpen(R.string.settings_session_title) }
        Entry(R.string.settings_context_compaction_title, Icons.Default.List, tint,
            if (state.contextCompactionEnabled) formatTokenCount(trigger) else stringResource(R.string.settings_context_compaction_disabled)
        ) { onOpen(R.string.settings_context_compaction_title) }
        Entry(R.string.settings_user_model, Icons.Default.Person, tint, stringResource(
            if (state.userModelAutoInfer) R.string.settings_user_model_enabled else R.string.settings_user_model_disabled
        )) { onOpen(R.string.settings_user_model) }
    }
}

@Composable
internal fun ToolsGroup(state: SettingsUiState, onTools: () -> Unit, onSkills: () -> Unit, onSearch: () -> Unit) {
    val tint = MaterialTheme.colorScheme.tertiary
    GroupCard(R.string.settings_group_tools) {
        Entry(R.string.settings_tool_management, Icons.Default.Build, tint,
            stringResource(R.string.settings_tool_management_desc, state.nonPluginTools.size, state.plugins.size), onTools)
        Entry(R.string.settings_skill_management, Icons.Default.Star, tint, state.skills.size.toString(), onSkills)
        Entry(R.string.settings_search_engine, Icons.Default.Search, tint, when (state.searchEngine) {
            "deepseek" -> "DeepSeek Search"
            "tavily" -> "Tavily"
            "bing" -> "Bing"
            else -> state.searchEngine
        }, onSearch)
    }
}

@Composable
internal fun AppearanceAndVoiceGroup(store: LocalStore, onVoice: () -> Unit) {
    val theme by store.themeMode.collectAsState(initial = "system")
    val language by store.languageMode.collectAsState(initial = "system")
    val oled by store.oledMode.collectAsState(initial = false)
    val backend by store.speechBackend.collectAsState(initial = "system")
    val speech by store.speechOutputEnabled.collectAsState(initial = false)
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current as? Activity
    val tint = MaterialTheme.colorScheme.secondary
    val themes = listOf("light", "dark", "system")
    val languages = listOf("system", "zh", "en")
    val dark = theme == "dark" || (theme == "system" && isSystemInDarkTheme())
    val controls = Modifier.fillMaxWidth().padding(start = 44.dp, bottom = 8.dp)
    GroupCard(R.string.settings_group_appearance_voice) {
        SettingsRow(stringResource(R.string.settings_theme), icon = { GroupIcon(Icons.Default.Face, tint) })
        ClawSeedSegmentedPill(
            listOf(stringResource(R.string.settings_theme_light), stringResource(R.string.settings_theme_dark),
                stringResource(R.string.settings_theme_system)),
            themes.indexOf(theme), { scope.launch { store.setThemeMode(themes[it]) } }, controls,
        )
        if (dark) {
            SettingsSwitchRow(stringResource(R.string.settings_oled_mode), oled,
                { value -> scope.launch { store.setOledMode(value) } }, icon = { GroupIcon(Icons.Default.Settings, tint) })
        }
        SettingsRow(stringResource(R.string.settings_language), icon = { GroupIcon(Icons.Default.Edit, tint) })
        ClawSeedSegmentedPill(
            listOf(stringResource(R.string.settings_language_system), stringResource(R.string.settings_language_chinese),
                stringResource(R.string.settings_language_english)),
            languages.indexOf(language), { index -> scope.launch {
                store.setLanguageMode(languages[index])
                activity?.recreate()
            } }, controls,
        )
        val engineName = stringResource(if (backend == "mimo") R.string.settings_voice_backend_mimo else R.string.settings_voice_backend_system)
        Entry(R.string.settings_voice, Icons.Default.PlayArrow, tint,
            if (speech) engineName else "$engineName · ${stringResource(R.string.settings_voice_off)}", onVoice)
    }
}

@Composable
internal fun DataAndRuntimeGroup(showDeveloper: Boolean, onOpen: (Int) -> Unit) {
    val tint = MaterialTheme.colorScheme.primary
    GroupCard(R.string.settings_group_data_runtime) {
        Entry(R.string.settings_data_management, Icons.Default.Share, tint) { onOpen(R.string.settings_data_management) }
        if (showDeveloper) Entry(R.string.settings_developer_options, Icons.Default.Settings, tint) {
            onOpen(R.string.settings_developer_options)
        }
    }
}
