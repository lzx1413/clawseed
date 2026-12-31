package dev.clawseed.demo.ui.settings

import android.app.Activity
import android.os.SystemClock
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import dev.clawseed.demo.ui.feel.Haptic
import dev.clawseed.demo.ui.feel.LocalFeel
import dev.clawseed.demo.ui.theme.AppAccent
import dev.clawseed.demo.ui.theme.ClawSeedMotion
import dev.clawseed.demo.ui.theme.ClawSeedSizes
import kotlin.math.abs
import kotlin.math.roundToInt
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
                subtitle = status?.provider ?: state.channelName,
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
    val archiveDays = ttlHoursToDays(state.sessionAutoArchiveHours).toIntOrNull() ?: 0
    val archive = if (archiveDays == 0) stringResource(R.string.settings_session_never_archive)
        else stringResource(R.string.settings_session_ttl_days, archiveDays)
    val sessionSummary = stringResource(R.string.settings_session_summary, ttl, archive)
    val threshold = state.contextCompactionThresholdPercent.toIntOrNull() ?: 80
    val trigger = (state.contextWindowTokens.toLongOrNull() ?: 0L) * threshold / 100
    GroupCard(R.string.settings_group_chat) {
        Entry(R.string.settings_session_title, Icons.Default.DateRange, tint, sessionSummary) { onOpen(R.string.settings_session_title) }
        Entry(R.string.settings_context_compaction_title, Icons.Default.List, tint,
            if (state.contextCompactionEnabled) formatTokenCount(trigger) else stringResource(R.string.settings_context_compaction_disabled)
        ) { onOpen(R.string.settings_context_compaction_title) }
    }
}

@Composable
internal fun ToolsGroup(state: SettingsUiState, onTools: () -> Unit, onSkills: () -> Unit, onMcp: () -> Unit, onSearch: () -> Unit) {
    val tint = MaterialTheme.colorScheme.primary
    GroupCard(R.string.settings_group_tools) {
        Entry(R.string.settings_tool_management, Icons.Default.Build, tint,
            stringResource(R.string.settings_tool_management_desc, state.nonPluginTools.size, state.plugins.size), onTools)
        Entry(R.string.settings_skill_management, Icons.Default.Star, tint, state.skills.size.toString(), onSkills)
        Entry(R.string.settings_mcp_servers, Icons.Default.Settings, tint,
            stringResource(R.string.settings_mcp_servers_desc, state.mcpServers.size,
                state.mcpServers.count { it.status == "connected" }), onMcp)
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
    val accentId by store.accentId.collectAsState(initial = "mist")
    val accentHue by store.accentHue.collectAsState(initial = 224f)
    val haptics by store.hapticsEnabled.collectAsState(initial = false)
    val backend by store.speechBackend.collectAsState(initial = "system")
    val speech by store.speechOutputEnabled.collectAsState(initial = false)
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current as? Activity
    val tint = MaterialTheme.colorScheme.primary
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
        val accent = AppAccent.fromId(accentId, accentHue)
        SettingsRow(
            stringResource(R.string.settings_accent),
            icon = { GroupIcon(Icons.Default.Star, tint) },
            trailing = {
                Text(stringResource(accent.label), style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
            },
        )
        ThemeSwatches(accent, AppAccent.presets + AppAccent.custom(accentHue), controls) { chosen ->
            scope.launch { store.setAccentId(chosen.id) }
        }
        if (accent.isCustom) {
            val lastHueWrite = remember { longArrayOf(0L) }
            HueSlider(
                hue = accentHue,
                modifier = controls.padding(top = 4.dp),
                onHue = { hue ->
                    val now = SystemClock.uptimeMillis()
                    if (now - lastHueWrite[0] >= 80) {
                        lastHueWrite[0] = now
                        scope.launch { store.setAccentHue(hue) }
                    }
                },
                onHueCommit = { hue ->
                    lastHueWrite[0] = SystemClock.uptimeMillis()
                    scope.launch { store.setAccentHue(hue) }
                },
            )
        }
        SettingsSwitchRow(
            stringResource(R.string.settings_haptics), haptics,
            { value -> scope.launch { store.setHapticsEnabled(value) } },
            icon = { GroupIcon(Icons.Default.Notifications, tint) },
        )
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

/** One dot per theme color, spread evenly; the selected one carries a ring and a check. */
@Composable
private fun ThemeSwatches(
    selected: AppAccent,
    options: List<AppAccent>,
    modifier: Modifier = Modifier,
    onSelect: (AppAccent) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val feel = LocalFeel.current
    Row(modifier.selectableGroup(), verticalAlignment = Alignment.CenterVertically) {
        options.forEach { accent ->
            val isSelected = accent == selected
            val label = stringResource(accent.label)
            val interaction = remember { MutableInteractionSource() }
            val pressed by interaction.collectIsPressedAsState()
            val pressScale by animateFloatAsState(
                targetValue = if (pressed) 0.88f else 1f,
                animationSpec = ClawSeedMotion.pressSpring(),
                label = "swatchPress",
            )
            val selectScale by animateFloatAsState(
                targetValue = if (isSelected) 1.06f else 1f,
                animationSpec = ClawSeedMotion.selectSpring(),
                label = "swatchSelect",
            )
            val checkProgress by animateFloatAsState(
                targetValue = if (isSelected) 1f else 0f,
                animationSpec = tween(ClawSeedMotion.Quick, easing = ClawSeedMotion.StandardEasing),
                label = "swatchCheck",
            )
            val borderWidth by animateDpAsState(
                targetValue = if (isSelected) 2.dp else 1.dp,
                animationSpec = tween(ClawSeedMotion.Quick, easing = ClawSeedMotion.StandardEasing),
                label = "swatchBorderWidth",
            )
            val borderColor by animateColorAsState(
                targetValue = if (isSelected) colors.primary else colors.outlineVariant,
                animationSpec = tween(ClawSeedMotion.Quick, easing = ClawSeedMotion.StandardEasing),
                label = "swatchBorderColor",
            )
            Box(
                Modifier
                    .weight(1f)
                    .height(ClawSeedSizes.TouchTarget)
                    .selectable(
                        selected = isSelected,
                        interactionSource = interaction,
                        indication = null,
                        role = Role.RadioButton,
                        onClick = {
                            if (!isSelected) feel.play(Haptic.Tick)
                            onSelect(accent)
                        },
                    )
                    .semantics { contentDescription = label },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier
                        .size(30.dp)
                        .graphicsLayer {
                            val scale = pressScale * selectScale
                            scaleX = scale
                            scaleY = scale
                        }
                        .background(accent.swatch, CircleShape)
                        .border(borderWidth, borderColor, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Default.Check, null,
                        Modifier
                            .size(14.dp)
                            .graphicsLayer {
                                alpha = checkProgress
                                val scale = 0.5f + 0.5f * checkProgress
                                scaleX = scale
                                scaleY = scale
                            },
                        tint = if (accent.swatch.luminance() > 0.5f) Color.Black else Color.White,
                    )
                }
            }
        }
    }
}

/**
 * The custom accent's hue track: a 0–360° gradient with the knob showing the
 * colour at that hue. The knob follows the finger; [onHue] is rate-limited by
 * the caller so the theme follows live without writing every frame.
 */
@Composable
private fun HueSlider(
    hue: Float,
    modifier: Modifier = Modifier,
    onHue: (Float) -> Unit,
    onHueCommit: (Float) -> Unit,
) {
    val wheel = remember { (0..360 step 15).map { AppAccent.custom(it.toFloat()).swatch } }
    val surface = MaterialTheme.colorScheme.surface
    val outline = MaterialTheme.colorScheme.outlineVariant
    val label = stringResource(R.string.settings_accent_hue)
    val scope = rememberCoroutineScope()
    val knob = remember { Animatable(hue.coerceIn(0f, 360f)) }
    var draggingHue by remember { mutableStateOf<Float?>(null) }
    val knobScale by animateFloatAsState(
        targetValue = if (draggingHue != null) 1.16f else 1f,
        animationSpec = ClawSeedMotion.pressSpring(),
        label = "hueKnobScale",
    )
    val hueNow by rememberUpdatedState(onHue)
    val hueCommit by rememberUpdatedState(onHueCommit)
    val shown = draggingHue ?: knob.value

    LaunchedEffect(hue) {
        val target = hue.coerceIn(0f, 360f)
        if (draggingHue == null && abs(knob.value - target) > 0.01f && abs(knob.targetValue - target) > 0.01f) {
            knob.animateTo(target, tween(ClawSeedMotion.Standard, easing = ClawSeedMotion.GlideEasing))
        }
    }

    fun hueAt(x: Float, width: Float, pad: Float): Float =
        ((x - pad) / (width - 2 * pad)).coerceIn(0f, 1f) * 360f

    Canvas(
        modifier
            .height(48.dp)
            .pointerInput(Unit) {
                val pad = 14.dp.toPx()
                detectTapGestures { offset ->
                    val target = hueAt(offset.x, size.width.toFloat(), pad)
                    scope.launch {
                        knob.animateTo(target, tween(ClawSeedMotion.Standard, easing = ClawSeedMotion.GlideEasing))
                    }
                    hueCommit(target)
                }
            }
            .pointerInput(Unit) {
                val pad = 14.dp.toPx()
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        val target = hueAt(offset.x, size.width.toFloat(), pad)
                        draggingHue = target
                        scope.launch { knob.snapTo(target) }
                        hueNow(target)
                    },
                    onDragEnd = {
                        draggingHue?.let { last ->
                            scope.launch { knob.snapTo(last) }
                            hueCommit(last)
                        }
                        draggingHue = null
                    },
                    onDragCancel = {
                        draggingHue?.let { last ->
                            scope.launch { knob.snapTo(last) }
                        }
                        draggingHue = null
                    },
                ) { change, _ ->
                    change.consume()
                    val target = hueAt(change.position.x, size.width.toFloat(), pad)
                    draggingHue = target
                    hueNow(target)
                }
            }
            .semantics {
                contentDescription = label
                stateDescription = "${(draggingHue ?: hue).roundToInt()}°"
                progressBarRangeInfo = ProgressBarRangeInfo((draggingHue ?: hue).coerceIn(0f, 360f), 0f..360f)
                setProgress { target ->
                    hueCommit(target.coerceIn(0f, 360f))
                    true
                }
            },
    ) {
        val pad = 14.dp.toPx()
        val trackHeight = 12.dp.toPx()
        val left = pad
        val right = size.width - pad
        val shownHue = draggingHue ?: knob.value
        drawRoundRect(
            brush = Brush.horizontalGradient(wheel, startX = left, endX = right),
            topLeft = Offset(left, (size.height - trackHeight) / 2f),
            size = Size(right - left, trackHeight),
            cornerRadius = CornerRadius(trackHeight / 2f),
        )
        val knobX = left + (shownHue.coerceIn(0f, 360f) / 360f) * (right - left)
        val thumb = AppAccent.custom(shownHue).swatch
        drawCircle(surface, radius = 14.dp.toPx() * knobScale, center = Offset(knobX, center.y))
        drawCircle(outline, radius = 14.dp.toPx() * knobScale, center = Offset(knobX, center.y),
            style = Stroke(1.dp.toPx()))
        drawCircle(thumb, radius = 10.dp.toPx() * knobScale, center = Offset(knobX, center.y))
    }
}

@Composable
internal fun DataAndRuntimeGroup(showDeveloper: Boolean, onOpen: (Int) -> Unit) {
    val tint = MaterialTheme.colorScheme.primary
    GroupCard(R.string.settings_group_data_runtime) {
        Entry(R.string.settings_permissions_title, Icons.Default.Lock, tint) {
            onOpen(R.string.settings_permissions_title)
        }
        Entry(R.string.settings_data_management, Icons.Default.Share, tint) { onOpen(R.string.settings_data_management) }
        if (showDeveloper) Entry(R.string.settings_developer_options, Icons.Default.Settings, tint) {
            onOpen(R.string.settings_developer_options)
        }
    }
}
